// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QObject>
#include <QPair>
#include <QList>
#include <QVariantMap>
#include <functional>

class Link;

// `SignIn` in QML: one account being linked, from the choice of the network to
// its last step.
class SignIn : public QObject
{
    Q_OBJECT
    // `idle`, `working`, `browser`, `input`, `qr`, `code`, `failed`
    Q_PROPERTY(QString step READ step NOTIFY stepChanged)
    // What the step says: a message, an address, a QR payload or a code.
    Q_PROPERTY(QString words READ words NOTIFY stepChanged)
    Q_PROPERTY(bool secret READ secret NOTIFY stepChanged)
    Q_PROPERTY(QString network READ network NOTIFY stepChanged)
    // WhatsApp for Android runs on this very device.
    Q_PROPERTY(bool androidHere READ androidHere CONSTANT)
    // The code goes to that WhatsApp, not to another phone.
    Q_PROPERTY(bool android MEMBER android_ NOTIFY stepChanged)
    Q_PROPERTY(bool typing READ typing NOTIFY typingChanged)
    // Telegram's own credentials have to be asked for.
    Q_PROPERTY(bool askTelegram READ askTelegram NOTIFY askTelegramChanged)
    Q_PROPERTY(bool demo READ demo CONSTANT)

public:
    explicit SignIn(Link *link, QObject *parent = nullptr);

    QString step() const { return step_; }
    QString words() const { return words_; }
    bool secret() const { return secret_; }
    QString network() const { return network_; }
    bool androidHere() const;
    bool typing() const { return typing_; }
    bool askTelegram() const { return askTelegram_; }
    bool demo() const { return qEnvironmentVariableIsSet("CONFLUENCE_DEMO"); }

    Q_INVOKABLE void prepare();
    // `start` is a `LoginStart`; empty values are left out.
    Q_INVOKABLE void begin(const QVariantMap &start);
    Q_INVOKABLE void answer(const QString &text);
    Q_INVOKABLE void cancel();
    Q_INVOKABLE void openAndroid();
    Q_INVOKABLE void typeInAndroid();

Q_SIGNALS:
    void stepChanged();
    void typingChanged();
    void askTelegramChanged();
    void linked();
    void toast(const QString &text);
    void openAddress(const QString &address);
    void copy(const QString &text);

private:
    void take(const QJsonObject &step);
    void show(const QString &step, const QString &words = {});
    void runHelper(const QStringList &arguments, bool asRoot, std::function<void(bool)> done);

    Link *link_;
    QString step_ = QStringLiteral("idle"), words_, network_;
    bool secret_ = false, android_ = false, typing_ = false, askTelegram_ = false;
    // A flow is under way; its id is negative until the daemon answers.
    bool active_ = false;
    qint64 flow_ = -1;
    int attempt_ = 0;
    // Steps that arrived before the id was known.
    QList<QPair<qint64, QJsonObject>> early_;
};
