// SPDX-License-Identifier: MIT OR Apache-2.0
// On-demand snapshots only. No key-event hook, typing history or provider work
// runs inside Fcitx. One bounded transaction belongs to one D-Bus connection.
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/userinterface.h>
#include <fcitx-utils/dbus/objectvtable.h>
#include <fcitx-utils/event.h>
// Newer Fcitx5 moved the event-source types out of event.h into this header.
// Older releases (Ubuntu 24.04 ships 5.1.7) do not have it, and keep them in
// event.h.
#if __has_include(<fcitx-utils/eventloopinterface.h>)
#include <fcitx-utils/eventloopinterface.h>
#endif
#include <fcitx-utils/unixfd.h>
#include <fcitx-utils/utf8.h>
#include <dbus_public.h>
#include <chrono>
#include <fcntl.h>
#include <optional>
#include <stdexcept>
#include <sys/stat.h>
#include <unistd.h>

namespace {
using Clock = std::chrono::steady_clock;
constexpr size_t MaxText = 32 * 1024;
// Also fits the Wayland text-input/input-method string limit.
constexpr size_t MaxReplacement = 4000;
constexpr auto Lifetime = std::chrono::seconds(120);

[[noreturn]] void refuse(const char *reason) {
    throw fcitx::dbus::MethodCallError("io.github.jondkinney.Hyprcorrect.Input1.Unavailable", reason);
}

bool validText(const std::string &text, size_t maximum) {
    if (text.size() > maximum || !fcitx::utf8::validate(text)) {
        return false;
    }
    for (auto c : fcitx::utf8::MakeUTF8CharRange(text)) {
        if ((c < 32 && c != '\n' && c != '\t') || (c >= 127 && c <= 159)) {
            return false;
        }
    }
    return true;
}

struct Snapshot {
    std::string text;
    unsigned cursor;
    bool operator==(const Snapshot &other) const {
        return text == other.text && cursor == other.cursor;
    }
};

Snapshot snapshot(fcitx::InputContext *ic) {
    if (!ic || !ic->hasFocus()) {
        refuse("no focused input context");
    }
    auto flags = ic->capabilityFlags();
    using Flag = fcitx::CapabilityFlag;
    if (!flags.test(Flag::SurroundingText) || flags.testAny(fcitx::CapabilityFlags(Flag::PasswordOrSensitive) | Flag::Terminal | Flag::Disable)) {
        refuse("input does not permit surrounding-text correction");
    }
    if (!ic->inputPanel().clientPreedit().empty() || !ic->inputPanel().preedit().empty()) {
        refuse("finish the current input-method composition first");
    }
    const auto &surrounding = ic->surroundingText();
    if (!surrounding.isValid()) { refuse("surrounding text is not valid"); }
    if (surrounding.cursor() != surrounding.anchor()) { refuse("input has an existing selection"); }
    if (!validText(surrounding.text(), MaxText)) { refuse("surrounding text is invalid or oversized"); }
    return {surrounding.text(), surrounding.cursor()};
}

// Only sealed memory files are accepted: no blocking pipes, pathname races,
// changing content or large D-Bus string allocations inside the input server.
std::string replacementFrom(const fcitx::UnixFD &file) {
    struct stat st {};
    constexpr int seals = F_SEAL_WRITE | F_SEAL_GROW | F_SEAL_SHRINK | F_SEAL_SEAL;
    int actual = fcntl(file.fd(), F_GET_SEALS);
    if (actual < 0 || (actual & seals) != seals || fstat(file.fd(), &st) ||
        !S_ISREG(st.st_mode) || st.st_size < 0 || st.st_size > static_cast<off_t>(MaxReplacement)) {
        refuse("replacement must be a bounded sealed memory file");
    }
    std::string result(static_cast<size_t>(st.st_size), '\0');
    if (pread(file.fd(), result.data(), result.size(), 0) != static_cast<ssize_t>(result.size()) ||
        !validText(result, MaxReplacement)) {
        refuse("invalid replacement text");
    }
    return result;
}

class Bridge final : public fcitx::AddonInstance, public fcitx::dbus::ObjectVTable<Bridge> {
public:
    explicit Bridge(fcitx::AddonManager *manager) : instance_(manager->instance()) {
        auto *dbus = manager->addon("dbus", true);
        auto *bus = dbus ? dbus->call<fcitx::IDBusModule::bus>() : nullptr;
        if (!bus || !bus->addObjectVTable("/hyprcorrect/input", "io.github.jondkinney.Hyprcorrect.Input1", *this)) {
            throw std::runtime_error("could not register Hyprcorrect input bridge");
        }
        for (auto type : {fcitx::EventType::InputContextFocusOut,
                          fcitx::EventType::InputContextReset,
                          fcitx::EventType::InputContextDestroyed,
                          fcitx::EventType::InputContextCapabilityChanged,
                          fcitx::EventType::InputContextCursorRectChanged,
                          fcitx::EventType::InputContextSurroundingTextUpdated}) {
            watches_.push_back(instance_->watchEvent(type, fcitx::EventWatcherPhase::Default,
                [this, type](fcitx::Event &event) {
                    if (!pending_ || static_cast<fcitx::InputContextEvent &>(event).inputContext() != pending_->context.get()) {
                        return;
                    }
                    if (pending_->applying && (type == fcitx::EventType::InputContextSurroundingTextUpdated ||
                                               type == fcitx::EventType::InputContextCursorRectChanged)) {
                        pending_->acknowledged |= type == fcitx::EventType::InputContextSurroundingTextUpdated;
                        return;
                    }
                    // Even moving away and back to identical text invalidates
                    // the transaction. A popup must use a separately verified
                    // accessible field to acquire a NEW transaction on return.
                    pending_->invalid = true;
                }));
        }
        expiry_ = instance_->eventLoop().addTimeEvent(CLOCK_MONOTONIC, fcitx::now(CLOCK_MONOTONIC) + 1000000, 0,
            [this](fcitx::EventSourceTime *event, uint64_t now) {
                if (pending_ && Clock::now() >= pending_->expires) {
                    pending_.reset();
                }
                event->setNextInterval(1000000);
                event->setOneShot();
                (void)now;
                return true;
            });
    }

    std::tuple<uint64_t, std::string, uint32_t, std::string> acquire(uint32_t version) {
        if (version != 1) {
            refuse("unsupported bridge protocol version");
        }
        auto *ic = instance_->mostRecentInputContext();
        auto state = snapshot(ic);
        pending_.emplace(Pending{ic->watch(), std::move(state), {}, currentMessage()->sender(),
                                 ++nextToken_, Clock::now() + Lifetime});
        return {pending_->token, pending_->original.text, pending_->original.cursor, ic->frontend()};
    }

    void apply(uint64_t token, uint32_t start, const fcitx::UnixFD &file) {
        auto &p = transaction(token);
        if (p.applying || p.invalid) {
            refuse("input changed while correction was pending");
        }
        auto *ic = p.context.get();
        if (!ic || !(snapshot(ic) == p.original) || start > p.original.cursor) {
            refuse("input no longer matches its snapshot");
        }
        auto replacement = replacementFrom(file);
        auto prefix = fcitx::utf8::nextNChar(p.original.text.begin(), start);
        auto suffix = fcitx::utf8::nextNChar(p.original.text.begin(), p.original.cursor);
        p.desired = {std::string(p.original.text.begin(), prefix) + replacement + std::string(suffix, p.original.text.end()),
                     start + static_cast<unsigned>(fcitx::utf8::length(replacement))};
        if (!validText(p.desired.text, MaxText)) {
            refuse("result exceeds input limits");
        }
        p.applying = true;
        p.acknowledged = false;
        // Pair deletion and insertion in one input-method event transaction.
        fcitx::InputContextEventBlocker blocker(ic);
        ic->deleteSurroundingText(static_cast<int>(start) - static_cast<int>(p.original.cursor), p.original.cursor - start);
        ic->commitString(replacement);
    }

    // 0 = waiting for a real frontend update, 1 = verified, 2 = invalidated.
    uint32_t check(uint64_t token) {
        auto &p = transaction(token);
        if (!p.applying || p.invalid || !p.context.isValid()) {
            return 2;
        }
        if (p.acknowledged && snapshot(p.context.get()) == p.desired) {
            pending_.reset();
            return 1;
        }
        return 0;
    }

    void cancel(uint64_t token) {
        (void)transaction(token);
        pending_.reset();
    }

private:
    struct Pending {
        fcitx::TrackableObjectReference<fcitx::InputContext> context;
        Snapshot original;
        Snapshot desired;
        std::string owner;
        uint64_t token;
        Clock::time_point expires;
        bool invalid = false;
        bool applying = false;
        bool acknowledged = false;
    };
    Pending &transaction(uint64_t token) {
        if (!pending_ || pending_->token != token || pending_->owner != currentMessage()->sender() ||
            Clock::now() >= pending_->expires) {
            refuse("expired or foreign input transaction");
        }
        return *pending_;
    }

    fcitx::Instance *instance_;
    std::optional<Pending> pending_;
    uint64_t nextToken_ = 0;
    std::vector<std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>>> watches_;
    std::unique_ptr<fcitx::EventSourceTime> expiry_;
    FCITX_OBJECT_VTABLE_METHOD(acquire, "Acquire", "u", "tsus");
    FCITX_OBJECT_VTABLE_METHOD(apply, "Apply", "tuh", "");
    FCITX_OBJECT_VTABLE_METHOD(check, "Check", "t", "u");
    FCITX_OBJECT_VTABLE_METHOD(cancel, "Cancel", "t", "");
};

class Factory final : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override {
        return new Bridge(manager);
    }
};
} // namespace

FCITX_ADDON_FACTORY(Factory)
