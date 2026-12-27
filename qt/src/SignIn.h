// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Steps.h"

#include <QJsonObject>
#include <QList>
#include <QObject>
#include <QPair>
#include <QTimer>
#include <QVariantMap>
#include <functional>
#include <optional>

class Accounts;
class Link;

// `SignIn` in QML: one account being linked, from the choice of the network to
// its last step.
class SignIn : public QObject
{
    Q_OBJECT
    // `idle`, `working`, `browser`, `input`, `qr`, `code`, `failed`, `done`
    Q_PROPERTY(QString step READ step NOTIFY stepChanged)
    // What the step says: a message, an address or a QR payload.
    Q_PROPERTY(QString words READ words NOTIFY stepChanged)
    // What the user does on the way that was chosen, in this order, and which
    // of that they are at, from zero. Less than that when nothing here can tell.
    Q_PROPERTY(QStringList way READ way NOTIFY stepChanged)
    Q_PROPERTY(int at READ at NOTIFY stepChanged)
    // The network it goes to: `whatsapp`, `telegram`, `beeper` or `matrix`.
    Q_PROPERTY(QString network READ network NOTIFY stepChanged)
    // What is asked for is typed hidden, or is a code of digits.
    Q_PROPERTY(bool secret READ secret NOTIFY stepChanged)
    Q_PROPERTY(bool numeric READ numeric NOTIFY stepChanged)
    // A code to be typed elsewhere, in the groups it is read in, and how long
    // it can be: empty when nobody says so.
    Q_PROPERTY(QStringList code READ code NOTIFY stepChanged)
    Q_PROPERTY(QString left READ left NOTIFY leftChanged)
    Q_PROPERTY(bool expired READ expired NOTIFY leftChanged)
    // It has just been copied.
    Q_PROPERTY(bool copied READ copied NOTIFY copiedChanged)
    // Who was linked: {name, address, known}. Nobody may have told who it is.
    Q_PROPERTY(QVariantMap account READ account NOTIFY stepChanged)
    // WhatsApp for Android runs on this very device.
    Q_PROPERTY(bool androidHere READ androidHere CONSTANT)
    // ARTON, which runs the WhatsApp of Android on this system, is here.
    Q_PROPERTY(bool artonHere READ artonHere CONSTANT)
    // The code goes to that WhatsApp, not to another phone.
    Q_PROPERTY(bool android READ android NOTIFY stepChanged)
    Q_PROPERTY(bool typing READ typing NOTIFY typingChanged)
    // Telegram's own credentials have to be asked for.
    Q_PROPERTY(bool askTelegram READ askTelegram NOTIFY askTelegramChanged)
    Q_PROPERTY(bool demo READ demo CONSTANT)
    // The networks an account can be of, in the order most people look for
    // them: [{id, name, help, icon, color}].
    Q_PROPERTY(QVariantList networks READ networks CONSTANT)

public:
    SignIn(Link *link, Accounts *accounts, QObject *parent = nullptr);

    // How long the page that says that it went well stays, the button that says
    // that the code was copied, and how often the time that is left is told.
    static inline int doneMs = 1200;
    static inline int copiedMs = 2000;
    static inline int tickMs = 500;

    QString step() const { return step_; }
    QString words() const { return words_; }
    QStringList way() const;
    int at() const { return at_.value_or(-1); }
    QString network() const;
    bool secret() const { return field_.kind == steps::Field::Password; }
    bool numeric() const { return field_.kind == steps::Field::Code; }
    QStringList code() const { return steps::groups(code_); }
    QString left() const;
    bool expired() const { return end_ && seconds_ <= 0; }
    bool copied() const { return copied_.isActive(); }
    QVariantMap account() const { return account_; }
    bool androidHere() const;
    bool artonHere() const;
    bool android() const { return route_ == steps::Route::WhatsappAndroid; }
    bool typing() const { return typing_; }
    bool askTelegram() const { return askTelegram_; }
    bool demo() const { return qEnvironmentVariableIsSet("CONFLUENCE_DEMO"); }
    QVariantList networks() const;

    Q_INVOKABLE void prepare();
    // `start` is a `LoginStart`; empty values are left out. `android`: the code
    // goes to the WhatsApp of this device.
    Q_INVOKABLE void begin(const QVariantMap &start, bool android = false);
    // The same once more.
    Q_INVOKABLE void again();
    // Whether something was typed that can be sent.
    Q_INVOKABLE bool ready(const QString &typed) const { return !steps::answer(field_, typed).isEmpty(); }
    Q_INVOKABLE void answer(const QString &typed);
    // Sends what is typed when it is a whole code. Tells whether it was.
    Q_INVOKABLE bool typed(const QString &text);
    // The page of the steps was left: what is under way is given up.
    Q_INVOKABLE void leave();
    Q_INVOKABLE void copyCode();
    Q_INVOKABLE void openAndroid();
    Q_INVOKABLE void typeInAndroid();
    // The account that was linked, when its old messages wait for a key. It is
    // told once.
    Q_INVOKABLE QString takeLocked();

Q_SIGNALS:
    void stepChanged();
    void leftChanged();
    void copiedChanged();
    void typingChanged();
    void askTelegramChanged();
    // It went well, and has been said for long enough.
    void over();
    void toast(const QString &text);
    void openAddress(const QString &address);
    void copy(const QString &text);

private:
    void take(const QJsonObject &step);
    void show(const QString &step, const QString &words = {});
    void fail(const QString &message);
    void finish(const QString &account);
    void giveUp();
    void count();
    void stopCounting();
    void runHelper(const QStringList &arguments, bool asRoot, std::function<void(bool)> done);

    Link *link_;
    Accounts *accounts_;
    QString step_ = QStringLiteral("idle"), words_, code_, linked_;
    QVariantMap account_;
    std::optional<steps::Route> route_;
    std::optional<int> at_;
    steps::Field field_{steps::Field::Words};
    bool typing_ = false, askTelegram_ = false;
    // How the one under way was started, for one more try. It may hold a
    // password: it goes with the page of the steps.
    QVariantMap last_;
    bool lastAndroid_ = false;
    // When the code can no longer be typed, by the clock on the wall: that one
    // goes on while the device sleeps.
    std::optional<qint64> end_;
    qint64 seconds_ = 0;
    QTimer tick_, copied_, done_;
    // A flow is under way; its id is negative until the daemon answers.
    bool active_ = false;
    qint64 flow_ = -1;
    int attempt_ = 0;
    // Steps that arrived before the id was known.
    QList<QPair<qint64, QJsonObject>> early_;
};
