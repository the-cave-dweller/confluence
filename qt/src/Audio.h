// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"

#include <QElapsedTimer>
#include <QJsonObject>
#include <QObject>
#include <QProcess>
#include <QTimer>
#include <memory>

class Calls;
class Conversation;
class QMediaPlayer;

// `Recorder` in QML: the voice message of the conversation on screen, to Opus
// in Ogg. The same GStreamer pipeline as the GTK interface, run by
// gst-launch-1.0, whose output carries the samples the level and the waveform
// are measured on.
//
// The microphone is open only while the conversation is in sight and nobody
// calls, and never longer than `limitMs`. A recording under way then ends and
// is kept: it waits in its own conversation to be sent or discarded there.
class Recorder : public QObject
{
    Q_OBJECT
    // Whether it records now.
    Q_PROPERTY(bool active READ active NOTIFY activeChanged)
    // Whether a finished recording waits.
    Q_PROPERTY(bool held READ held NOTIFY activeChanged)
    Q_PROPERTY(int level READ level NOTIFY ticked)
    Q_PROPERTY(qint64 elapsed READ elapsed NOTIFY ticked)

public:
    Recorder(ChatList *chats, Conversation *chat, Calls *calls, QObject *parent = nullptr);
    ~Recorder() override;
    bool active() const;
    bool held() const;
    int level() const;
    // Of the one that is recorded, or the length of the one that waits.
    qint64 elapsed() const;
    // Shorter in tests.
    static inline int limitMs = 30 * 60 * 1000;

    // Only one for each conversation: not while another waits.
    Q_INVOKABLE void start();
    // Ends it and keeps it.
    Q_INVOKABLE void keep();
    // The finished message comes in `recorded`.
    Q_INVOKABLE void send();
    Q_INVOKABLE void discard();
    // One that was not sent waits again, unless there is another by now: then
    // nothing refers to its file any more.
    void giveBack(const QString &account, const QString &chat, const QJsonObject &media);

Q_SIGNALS:
    void activeChanged();
    void ticked();
    void recorded(const QString &account, const QString &chat, const QJsonObject &media);
    void failed();

private:
    struct Take {
        ChatKey chat;
        QString path;
        // Until its file is complete.
        QProcess *process = nullptr;
        QByteArray samples;
        QList<int> levels;
        QElapsedTimer clock;
        qint64 length = 0;
        enum { Recording, Kept, Sent } state = Recording;
        // The message, once the file is complete.
        QJsonObject media;
    };
    using TakePtr = std::shared_ptr<Take>;

    TakePtr shown() const { return takes_.value(chat_); }
    void setChat(const ChatKey &chat);
    void forget(const ChatKey &chat);
    void measure(Take &take);
    void end(Take &take);
    void ended(const TakePtr &take);
    void lose(const TakePtr &take);
    void drop(Take &take);
    void tellState();

    // The conversation on screen, and the recording of each.
    ChatKey chat_;
    QHash<ChatKey, TakePtr> takes_;
    QTimer tick_;
};

// `Player` in QML: one for the whole program, so starting a file stops the
// one before. With CONFLUENCE_AUDIO_SINK in the environment, which tests set,
// it opens no sound device: Qt cannot play into the GStreamer element the
// variable names, so it plays at the same pace into nothing.
class Player : public QObject
{
    Q_OBJECT
    Q_PROPERTY(QString path READ path NOTIFY changed)
    Q_PROPERTY(bool playing READ playing NOTIFY changed)
    Q_PROPERTY(qint64 position READ position NOTIFY positionChanged)
    Q_PROPERTY(qint64 length READ length NOTIFY changed)

public:
    explicit Player(QObject *parent = nullptr);
    ~Player() override;
    QString path() const { return path_; }
    bool playing() const;
    qint64 position() const;
    qint64 length() const;

    Q_INVOKABLE void toggle(const QString &path);
    // Something else is to be heard.
    Q_INVOKABLE void pause();
    Q_INVOKABLE void stop();

Q_SIGNALS:
    void changed();
    void positionChanged();
    void failed();

private:
    std::unique_ptr<QMediaPlayer> player_;
    QString path_;
};
