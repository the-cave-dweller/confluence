// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"
#include "Hold.h"
#include "Track.h"

#include <QElapsedTimer>
#include <QJsonObject>
#include <QObject>
#include <QTimer>
#include <QVariantList>
#include <memory>
#include <optional>

class Calls;
class Conversation;
class Microphone;

// `Recorder` in QML: the voice message of the conversation on screen, to Opus
// in Ogg. It lasts for as long as a finger holds the microphone, or goes on by
// itself; it can be paused, and heard before it is sent.
//
// The microphone is open only while the conversation is in sight and nobody
// calls, and never longer than `limitMs`. A recording under way, paused or not,
// then ends and is kept: it waits in its own conversation to be sent or
// discarded there.
class Recorder : public QObject, private hold::Records
{
    Q_OBJECT
    // What there is of a recording: `held` by a finger, `runs` without one,
    // `paused`, `kept` when it is over and waits, or nothing.
    Q_PROPERTY(QString look READ look NOTIFY changed)
    // Whether the microphone is open.
    Q_PROPERTY(bool active READ active NOTIFY changed)
    // The finger is on it for longer than a tap: it is told how to do without.
    Q_PROPERTY(bool lasts READ lasts NOTIFY ticked)
    // How much is seen of the hint about sliding, 0 to 1.
    Q_PROPERTY(qreal hint READ hint NOTIFY slid)
    // Of the one that is recorded, or the length of the one that waits. The
    // time it was paused is no part of it.
    Q_PROPERTY(qint64 elapsed READ elapsed NOTIFY ticked)
    // How loud the last tenths of a second were, 0 to 100, while it records.
    Q_PROPERTY(QVariantList levels READ levels NOTIFY ticked)
    Q_PROPERTY(int step MEMBER STEP_MS CONSTANT)
    // How many tenths of a second there were in all, while it records.
    Q_PROPERTY(int counted READ counted NOTIFY ticked)
    // How loud all of it is, while it can be heard.
    Q_PROPERTY(QVariantList waveform READ waveform NOTIFY ticked)

public:
    Recorder(ChatList *chats, Conversation *chat, Calls *calls, QObject *parent = nullptr);
    ~Recorder() override;
    QString look() const;
    bool active() const;
    // Whether one is there that is paused, or over.
    bool paused() const;
    bool kept() const;
    bool lasts() const;
    qreal hint() const { return hint_; }
    qint64 elapsed() const;
    QVariantList levels() const;
    int counted() const;
    QVariantList waveform() const;
    // What was recorded so far, while that can be heard.
    std::optional<Track> soFar() const;
    // Both are shorter in tests.
    static inline int limitMs = 30 * 60 * 1000;
    // What is shorter is thrown away: a button that was touched by accident.
    static inline int leastMs = 700;
    // Bars of what is recorded now.
    static constexpr int LEVELS = 40;
    // Each stands for so many milliseconds.
    static constexpr int STEP_MS = 100;

    // A finger is put on the microphone, is so far from there, and goes; or
    // something else took it away.
    Q_INVOKABLE void press();
    Q_INVOKABLE void moves(qreal x, qreal y);
    Q_INVOKABLE void release();
    Q_INVOKABLE void lose();

    // Only one for each conversation: not while another waits.
    Q_INVOKABLE bool start() override;
    Q_INVOKABLE void pause();
    Q_INVOKABLE void resume();
    // Ends it and keeps it. What waits already is not heard any more.
    Q_INVOKABLE void keep();
    // The finished message comes in `recorded`.
    Q_INVOKABLE void send() override;
    Q_INVOKABLE void discard();
    // The program ends: one that is under way is kept with its chat, if the
    // conversation keeps what waits there. Returns once its file is complete.
    void finish();
    // One that was not sent waits again, unless there is another by now: then
    // nothing refers to its file any more.
    void giveBack(const QString &account, const QString &chat, const QJsonObject &media);

Q_SIGNALS:
    // `look` is another, or it is that of another recording.
    void changed();
    void ticked();
    void slid();
    // What was recorded goes on, or is not in sight any more: it is not to be
    // heard from here on.
    void hushed();
    void recorded(const QString &account, const QString &chat, const QJsonObject &media);
    void toast(const QString &text);

private:
    struct Take {
        ChatKey chat;
        QString path;
        // Until its file is complete.
        std::shared_ptr<Microphone> microphone;
        // Since it was begun or went on, unless it is paused.
        QElapsedTimer clock;
        // How long the microphone was open before that.
        qint64 before = 0;
        qint64 length = 0;
        enum { Recording, Paused, Kept, Sent } state = Recording;
        // The message, once the file is complete.
        QJsonObject media;
        // Whether it is not over yet.
        bool lasts() const { return state == Recording || state == Paused; }
        // How long the microphone was open for it, whatever it heard.
        qint64 open() const { return before + (clock.isValid() ? clock.elapsed() : 0); }
    };
    using TakePtr = std::shared_ptr<Take>;

    void cancel() override;
    void lock() override;
    void slide(qreal hint);
    TakePtr shown() const { return takes_.value(chat_); }
    void setChat(const ChatKey &chat);
    void forget(const ChatKey &chat);
    void follow(const ChatKey &old, const ChatKey &now);
    bool end(const TakePtr &take);
    void ended(const TakePtr &take);
    void lose(const TakePtr &take, const QString &why);
    static std::shared_ptr<Microphone> drop(Take &take);
    void tellState();

    // Where a recording that waits is kept for the next time.
    Conversation *conversation_;
    // The conversation on screen, and the recording of each.
    ChatKey chat_;
    QHash<ChatKey, TakePtr> takes_;
    QTimer tick_;
    Hold hold_;
    QElapsedTimer now_;
    qreal hint_ = 1;
};
