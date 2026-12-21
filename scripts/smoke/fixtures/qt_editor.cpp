// Минимальное поле ввода для проверки вставки на живом Wayland.
// Печатает события клавиш и полный текст в stdout, по одному JSON на строку.
#include <QApplication>
#include <QClipboard>
#include <QFile>
#include <QJsonDocument>
#include <QJsonObject>
#include <QKeyEvent>
#include <QPlainTextEdit>
#include <QTimer>
#include <iostream>

void log(QJsonObject value) {
    std::cout << QJsonDocument(value).toJson(QJsonDocument::Compact).constData()
              << std::endl;
}

class Editor : public QPlainTextEdit {
    void keyPressEvent(QKeyEvent *event) override {
        log({{"event", "key"},
             {"key", event->key()},
             {"scan", int(event->nativeScanCode())},
             {"mods", int(event->modifiers())},
             {"text", event->text()}});
        if (qEnvironmentVariableIsSet("PROBE_PARTIAL")
            && event->matches(QKeySequence::SelectAll)) {
            auto cursor = textCursor();
            auto prefix = qEnvironmentVariable("PROBE_PREFIX");
            auto source = qEnvironmentVariable("PROBE_SOURCE");
            cursor.setPosition(prefix.size());
            cursor.setPosition(prefix.size() + source.size(), QTextCursor::KeepAnchor);
            setTextCursor(cursor);
            // Для программно выбранного диапазона Qt не публикует primary
            // так, как при обычном Shift+стрелки. Отдаём реальное выделение
            // поля приватному компоновщику теста, не подменяя Ctrl+V.
            auto selected = cursor.selectedText();
            selected.replace(QChar::ParagraphSeparator, QChar('\n'));
            QApplication::clipboard()->setText(selected, QClipboard::Selection);
            return;
        }
        QPlainTextEdit::keyPressEvent(event);
    }
};

int main(int argc, char **argv) {
    QApplication app(argc, argv);
    app.setApplicationName("puptr-input-probe");
    Editor editor;
    editor.setWindowTitle("puptr-input-probe");
    editor.resize(640, 400);
    editor.setPlainText(qEnvironmentVariable("PROBE_PREFIX")
        + qEnvironmentVariable("PROBE_SOURCE", "Original draft\n\n* First\n* Second")
        + qEnvironmentVariable("PROBE_SUFFIX"));
    editor.show();
    QObject::connect(&editor, &QPlainTextEdit::textChanged, [&] {
        log({{"event", "text"}, {"text", editor.toPlainText()}});
    });
    QTimer::singleShot(1200, [&] {
        editor.setFocus();
        editor.selectAll();
        log({{"event", "ready"},
             {"focus", editor.hasFocus()},
             {"clipboard", app.clipboard()->text()}});
    });
    QTimer inspect;
    QObject::connect(&inspect, &QTimer::timeout, [&] {
        auto path = qEnvironmentVariable("PROBE_INSPECT_FILE");
        if (!path.isEmpty() && QFile::exists(path)) {
            QFile::remove(path);
            log({{"event", "state"}, {"text", editor.toPlainText()}});
        }
    });
    inspect.start(50);
    QTimer::singleShot(15000, &app, &QApplication::quit);
    return app.exec();
}
