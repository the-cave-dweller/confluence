// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QObject>
#include <QPointer>
#include <QString>

class Settings;

// The Enter key of the field that a message is written in: it sends what is
// there or begins a new line, as the user wants it. A keyboard on the screen may
// give the new line as text and not as a key: that is the same.
class EnterKey : public QObject
{
    Q_OBJECT
    // Whoever has the keyboard.
    Q_PROPERTY(QObject *field READ field WRITE setField NOTIFY changed)
    // Whether the window is a wide one, which has a keyboard to write with.
    Q_PROPERTY(bool wide MEMBER wide_ NOTIFY changed)

public:
    // The daemon keeps what the user wants.
    static void setSettings(Settings *settings);
    // Whether it sends what is written: with `auto`, `on` or `off` chosen, and
    // these keys held.
    static bool sends(const QString &choice, bool wide, Qt::KeyboardModifiers held);

    explicit EnterKey(QObject *parent = nullptr);
    QObject *field() const { return field_; }
    void setField(QObject *field);
    bool eventFilter(QObject *object, QEvent *event) override;

Q_SIGNALS:
    void changed();
    // What is written is to be sent.
    void sent();

private:
    void ask();

    QPointer<QObject> field_;
    bool wide_ = false;
    // As the daemon last said it, also while it is away.
    QString choice_ = QStringLiteral("auto");
};
