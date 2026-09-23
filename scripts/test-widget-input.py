#!/usr/bin/env python3
"""Native AT-SPI writes to real GTK 3/4, Qt Widgets and Qt Quick controls.

Uses the isolated Xvfb fixture from test-writer-input.py, a private bus, synthetic
text and no input-method addon. Run one toolkit per process: gtk3|gtk4|qt|qml.
Requires Python UNO/PyGObject, PySide6 for Qt, and Xvfb (or HYPRCORRECT_TEST_XVFB).
"""
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import time

os.environ['HYPRCORRECT_TEST_HEADLESS'] = '1'
spec = importlib.util.spec_from_file_location('desktop', Path(__file__).with_name('test-writer-input.py'))
t = importlib.util.module_from_spec(spec)
spec.loader.exec_module(t)


def main(toolkit):
    children = []
    widgets = []
    os.environ.update(QT_QPA_PLATFORM='xcb', QT_IM_MODULE='', QT_QPA_PLATFORMTHEME='',
                      QT_LINUX_ACCESSIBILITY_ALWAYS_ON='1', GTK_A11Y='atspi')
    if toolkit in ('gtk3', 'gtk4'):
        import gi
        gi.require_version('Gtk', '3.0' if toolkit == 'gtk3' else '4.0')
        from gi.repository import Gtk
        window = Gtk.Window(title='Hyprcorrect widget fixture')
        window.set_default_size(600, 500)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=5)
        add = box.add if toolkit == 'gtk3' else box.append
        (window.add if toolkit == 'gtk3' else window.set_child)(box)
        for kind, widget in [('entry', Gtk.Entry()), ('search', Gtk.SearchEntry()), ('textview', Gtk.TextView())]:
            add(widget)
            if kind == 'textview':
                buffer = widget.get_buffer()
                seed = lambda text, pos, b=buffer, w=widget: (b.set_text(text), b.place_cursor(b.get_iter_at_offset(pos)), w.grab_focus())
                read = lambda b=buffer: (b.get_text(b.get_start_iter(), b.get_end_iter(), True), b.get_iter_at_mark(b.get_insert()).get_offset())
            else:
                seed = lambda text, pos, w=widget: (w.set_text(text), w.grab_focus(), w.set_position(pos))
                read = lambda w=widget: (w.get_text(), w.get_position())
            widgets.append((kind, widget, seed, read))
        if toolkit == 'gtk3': window.show_all()
        window.present()
        close = window.destroy
    elif toolkit == 'qt':
        from PySide6.QtWidgets import QApplication, QWidget, QVBoxLayout, QLineEdit, QTextEdit, QPlainTextEdit, QComboBox
        from PySide6.QtGui import QTextCursor
        app = QApplication([])
        window = QWidget()
        layout = QVBoxLayout(window)
        for kind, widget in [('line', QLineEdit()), ('combo', QComboBox()), ('plain', QPlainTextEdit()), ('rich', QTextEdit())]:
            layout.addWidget(widget)
            edit = widget
            if kind == 'combo':
                widget.setEditable(True)
                edit = widget.lineEdit()
            if kind in ('line', 'combo'):
                seed = lambda text, pos, w=edit: (w.setText(text), w.setFocus(), w.setCursorPosition(len(text[:pos].encode('utf-16-le'))//2))
                read = lambda w=edit: (w.text(), len(w.text().encode('utf-16-le')[:w.cursorPosition()*2].decode('utf-16-le')))
            else:
                def seed(text, pos, w=edit):
                    w.setPlainText(text); w.setFocus()
                    cursor = w.textCursor(); cursor.setPosition(len(text[:pos].encode('utf-16-le'))//2); w.setTextCursor(cursor)
                read = lambda w=edit: (w.toPlainText(), len(w.toPlainText().encode('utf-16-le')[:w.textCursor().position()*2].decode('utf-16-le')))
            widgets.append((kind, edit, seed, read))
        window.resize(600, 500); window.show(); window.activateWindow()
        original = t.pump
        def pump(): app.processEvents(); original()
        t.pump = pump
        close = window.close
    elif toolkit == 'qml':
        from PySide6.QtGui import QGuiApplication
        from PySide6.QtQml import QQmlApplicationEngine
        from PySide6.QtQuick import QQuickItem
        from PySide6.QtCore import QObject
        app = QGuiApplication([])
        engine = QQmlApplicationEngine()
        engine.loadData(b'''import QtQuick
import QtQuick.Controls
ApplicationWindow { visible: true; width: 600; height: 400
 Column { spacing: 12
  TextField { objectName: "field"; width: 550 }
  TextArea { objectName: "area"; width: 550; height: 120 }
  ComboBox { objectName: "combo"; width: 550; editable: true; model: ["fixture"] }
 }
}''')
        assert engine.rootObjects(), 'QML fixture did not load'
        window = engine.rootObjects()[0]
        # Bare Xvfb has no window manager to activate a newly mapped window.
        # forceActiveFocus() alone sets the item's logical focus only.
        window.requestActivate()
        for kind in ['field', 'area', 'combo']:
            widget = window.findChild(QObject, kind)
            if kind == 'combo': widget = widget.property('contentItem')
            def seed(text, pos, w=widget):
                w.setProperty('text', text); w.forceActiveFocus(); w.setProperty('cursorPosition', len(text[:pos].encode('utf-16-le'))//2)
            read = lambda w=widget: (w.property('text'), len(w.property('text').encode('utf-16-le')[:w.property('cursorPosition')*2].decode('utf-16-le')))
            widgets.append((kind, widget, seed, read))
        original = t.pump
        def pump(): app.processEvents(); original()
        t.pump = pump
        close = window.close
    else: raise ValueError('expected gtk3|gtk4|qt|qml')

    def settle():
        for _ in range(20):t.pump();time.sleep(.01)

    def helper():
        child = subprocess.Popen([t.BINARY, 'input', 'accessibility', str(os.getpid())], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        children.append(child)
        return child

    failures = []
    try:
        settle()
        for kind, widget, seed, read in widgets:
            for source, cursor, desired, end in [
                ('one teh suffix', 7, 'one those suffix', 9),
                ('First. teh next. tail', 16, 'First. the next. tail', 16),
                ('😀 café teh suffix', 10, '😀 café those suffix', 12),
                ('one teh suffix', 7, 'one 😀 suffix', 5),
                ('one 😀 suffix', 5, 'one the suffix', 7),
                ('one teh suffix', 7, 'one café suffix', 8),
                ('one teh suffix', 7, 'one e\u0301 suffix', 6),
            ]:
                seed(source, cursor);settle()
                child = helper()
                try:
                    assert read() == (source, cursor), ('fixture caret', read())
                    assert t.frame(child) == (source, len(source[:cursor].encode()))
                    child.stdin.write(str(len(desired[:end].encode())).encode()+b'\0'+desired.encode()+b'\0');child.stdin.flush()
                    assert t.frame(child) == (desired, len(desired[:end].encode()))
                    assert child.wait(timeout=3) == 0
                    assert read() == (desired, end), read()
                except Exception as error:
                    failures.append((kind, source, str(error), read()))
                finally:
                    if child.poll() is None: child.kill()
                    child.wait(timeout=3)
            print(('FAIL' if any(f[0]==kind for f in failures) else 'PASS')+': '+toolkit+' '+kind+' native word/sentence, Unicode, caret and suffix', flush=True)
        # These controls can retain internal cursor positions while disabled
        # or read-only. Acquiring them must still fail before returning text.
        kind, widget, seed, read = widgets[0]
        seed('one teh suffix',7);settle()
        child=helper();assert t.frame(child)==('one teh suffix',7)
        child.stdin.write(b'7\0one a\nb suffix\0');child.stdin.flush()
        deadline=time.monotonic()+4
        while child.poll() is None and time.monotonic()<deadline:t.pump();time.sleep(.01)
        assert child.poll() is not None and child.returncode!=0 and read()==('one teh suffix',7),'single-line replacement mutated the field'
        print('PASS:',toolkit,'single-line control rejects line breaks before deletion',flush=True)
        for _, other, _, _ in widgets[1:]:
            if toolkit.startswith('gtk'):other.set_sensitive(False)
            elif toolkit=='qt':other.setEnabled(False)
            else:other.setProperty('enabled',False)
        protections = ['readonly','disabled','password']
        if toolkit == 'gtk4':
            protections += ['password-purpose', 'pin-purpose']
        for protection in protections:
            seed('synthetic secret',7);settle()
            if toolkit.startswith('gtk'):
                if protection=='readonly':widget.set_editable(False)
                elif protection=='disabled':widget.set_sensitive(False)
                elif protection=='password':widget.set_visibility(False)
                else:widget.set_input_purpose(Gtk.InputPurpose.PASSWORD if protection=='password-purpose' else Gtk.InputPurpose.PIN)
                undo=lambda: (widget.set_editable(True),widget.set_sensitive(True),widget.set_visibility(True),widget.set_input_purpose(Gtk.InputPurpose.FREE_FORM))
            elif toolkit=='qt':
                if protection=='readonly':widget.setReadOnly(True)
                elif protection=='disabled':widget.setEnabled(False)
                else:widget.setEchoMode(QLineEdit.Password)
                undo=lambda: (widget.setReadOnly(False),widget.setEnabled(True),widget.setEchoMode(QLineEdit.Normal))
            else:
                if protection=='readonly':widget.setProperty('readOnly',True)
                elif protection=='disabled':widget.setProperty('enabled',False)
                else:widget.setProperty('echoMode',2)
                undo=lambda: (widget.setProperty('readOnly',False),widget.setProperty('enabled',True),widget.setProperty('echoMode',0))
            try:
                settle();child=helper()
                deadline=time.monotonic()+4
                while child.poll() is None and time.monotonic()<deadline:t.pump();time.sleep(.01)
                assert child.poll() is not None and child.returncode!=0, protection+' was acquired'
                assert not child.stdout.read() and read()[0]=='synthetic secret'
                print('PASS:',toolkit,protection,'refused untouched',flush=True)
            finally:undo();settle()
        for kind, source, error, actual in failures:
            print('DETAIL', kind, repr(source), error, actual, flush=True)
        assert not failures, f'{len(failures)} widget cases failed'
    finally:
        close()
        for child in children:
            if child.poll() is None: child.kill()
            child.wait(timeout=3)
        if toolkit in ('qt', 'qml'): app.shutdown()


if __name__ == '__main__':
    with t.isolated_display(): main(sys.argv[1])
