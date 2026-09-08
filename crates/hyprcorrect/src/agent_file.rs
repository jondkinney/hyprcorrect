//! An external-editor transaction: the agent owns the draft file; we acquire
//! and replace one checked snapshot. A random marker gives the actual cursor.

use hyprcorrect_core::input::{Action, Snapshot};
use hyprcorrect_core::secure_fs::{self, ExpectedFile};
use std::io::Write;
use std::path::Path;

// Larger than the correction limit so an oversized draft can still have its
// temporary cursor marker removed without invoking a provider.
const MAX_DRAFT: usize = 512 * 1024;

pub fn correct(path: &Path, action: Action, cleanup_only: bool) -> Result<(), String> {
    let token = String::from_utf8(super::input_cli::read_stdin(40)?)
        .map_err(|_| "invalid cursor marker")?;
    if token.len() != 40
        || !token.starts_with("HCURSOR_")
        || !token[8..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("invalid cursor marker".into());
    }
    // Zero-width format/variation characters avoid flashing a random token in
    // the draft. Both sides derive exactly the same 128-bit per-request mark.
    let marker = format!(
        "\u{2060}{}\u{2060}",
        token[8..]
            .chars()
            .map(|c| char::from_u32(0xfe00 + c.to_digit(16).unwrap()).unwrap())
            .collect::<String>()
    );
    let original = secure_fs::read_limited(path, MAX_DRAFT)
        .map_err(|e| e.to_string())?
        .ok_or("draft disappeared")?;
    let marked = std::str::from_utf8(&original.bytes).map_err(|_| "draft is not UTF-8")?;
    let (text, cursor) = if cleanup_only && !marked.contains(&marker) {
        (marked.to_string(), marked.len())
    } else {
        remove_marker(marked, &marker)?
    };
    // Commit marker cleanup before any fallible/slow provider work. If a
    // provider fails or this process is killed, the app reloads its own draft.
    secure_fs::atomic_write_checked(
        path,
        text.as_bytes(),
        original.identity.permissions(),
        ExpectedFile::Matching(original.identity),
    )
    .map_err(|e| e.to_string())?;
    let cleaned = secure_fs::read_limited(path, MAX_DRAFT)
        .map_err(|e| e.to_string())?
        .ok_or("draft disappeared")?;
    if cleaned.bytes != text.as_bytes() {
        return Err("draft changed during cleanup".into());
    }
    // A killed/timed-out correction can still acknowledge successful cleanup.
    std::io::stdout()
        .write_all(b"CLEAN\n")
        .and_then(|_| std::io::stdout().flush())
        .map_err(|e| e.to_string())?;
    let result = if cleanup_only {
        Ok(text.clone())
    } else {
        Snapshot::new(text.clone(), cursor)
            .and_then(|snapshot| super::input_cli::correct_snapshot(snapshot, action))
            .map(|snapshot| snapshot.text)
    };
    let (output, error) = match result {
        Ok(output) => (output, None),
        Err(error) => (text, Some(error)),
    };
    secure_fs::atomic_write_checked(
        path,
        output.as_bytes(),
        cleaned.identity.permissions(),
        ExpectedFile::Matching(cleaned.identity),
    )
    .map_err(|e| e.to_string())?;
    // Only metadata crosses back to the terminal proxy; never the prompt.
    let response = serde_json::json!({"clean": true, "error": error.is_some()});
    std::io::stdout()
        .write_all(response.to_string().as_bytes())
        .map_err(|e| e.to_string())
}

fn remove_marker(marked: &str, token: &str) -> Result<(String, usize), String> {
    let mut positions = marked.match_indices(token);
    let (cursor, _) = positions
        .next()
        .ok_or("cursor marker missing; draft left unchanged")?;
    if positions.next().is_some() {
        return Err("ambiguous cursor marker; draft left unchanged".into());
    }
    let mut text = marked.to_string();
    text.replace_range(cursor..cursor + token.len(), "");
    Ok((text, cursor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyprcorrect_core::input::Boundary;

    #[test]
    fn marker_selects_exact_cursor_even_among_repeated_words_and_unicode() {
        let token = "HCURSOR_0123456789abcdef0123456789abcdef";
        let (text, cursor) = remove_marker(&format!("teh café teh{token} suffix"), token).unwrap();
        let snapshot = Snapshot::new(text, cursor).unwrap();
        let target = snapshot.target(Boundary::Word).unwrap();
        assert_eq!(target.original(), "teh");
        assert_eq!(
            target.replace(&snapshot, "the").unwrap().text,
            "teh café the suffix"
        );
        assert!(remove_marker("no marker", token).is_err());
        assert!(remove_marker(&token.repeat(2), token).is_err());
    }
}
