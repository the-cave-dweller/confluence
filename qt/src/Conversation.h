// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"
#include "Media.h"
#include "Paging.h"

#include <QAbstractListModel>
#include <QSet>
#include <QSize>
#include <QTimer>
#include <QVariantList>
#include <functional>

class Accounts;
class Link;
class Transfers;

// `Chat` in QML: the conversation on screen. As a model it lists its
// messages, the newest first, for a list that grows upwards.
class Conversation : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(bool open READ isOpen NOTIFY chatChanged)
    Q_PROPERTY(QString account READ account NOTIFY chatChanged)
    Q_PROPERTY(QString chat READ chat NOTIFY chatChanged)
    Q_PROPERTY(QString name READ name NOTIFY headerChanged)
    Q_PROPERTY(QString avatar READ avatar NOTIFY headerChanged)
    Q_PROPERTY(QString detail READ detail NOTIFY headerChanged)
    Q_PROPERTY(bool calls READ calls NOTIFY headerChanged)
    Q_PROPERTY(bool loading READ loading NOTIFY loadingChanged)
    Q_PROPERTY(bool more READ more NOTIFY loadingChanged)
    // Whether a download can be stopped.
    Q_PROPERTY(bool stoppable READ stoppable NOTIFY stoppableChanged)
    // {id, who, what} of the message being replied to, or empty.
    Q_PROPERTY(QVariantMap reply READ reply NOTIFY replyChanged)
    // What stands in the entry. It stays with its conversation when another is
    // opened: at `opened`, the entry shows the draft of the new one.
    Q_PROPERTY(QString draft READ draft WRITE setDraft)

public:
    enum Role {
        IdRole = Qt::UserRole + 1, KindRole, OutgoingRole, BodyRole, SenderRole, TimeRole, DayRole, StatusRole, EditedRole, ReactionsRole,
        QuotedRole, QuoteWhoRole, QuoteWhatRole,
        // Of its media: where the file is or was, the small preview that came
        // with it, and what the interface shows of the two: `here`,
        // `remote`, `waiting`, `downloading`, `failed` or `gone`.
        PathRole, ThumbnailRole, ViewRole, PercentRole, NoteRole, FileLineRole, FileIconRole,
        // Whether it can be drawn: a picture whose file is here and cannot be
        // read is a file like any other.
        DrawableRole, AnimatedRole, WidthRole, HeightRole, FileRole, LengthRole, WaveformRole,
        // Of a voice message or an audio file: the line under it while it is not
        // loaded, who sent it, whether the user has yet to listen to it, and
        // whether the other side listened to the user's own.
        CaptionRole, WhoRole, UnheardRole, PlayedRole,
        // Why it was not sent, when the network says so.
        ProblemRole,
        MenuRole,
    };

    Conversation(Link *link, Accounts *accounts, ChatList *chats, Transfers *transfers, QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    bool isOpen() const { return !chat_.isEmpty(); }
    ChatKey key() const { return {account(), chat()}; }
    QString account() const { return chat_["account"].toString(); }
    QString chat() const { return chat_["id"].toString(); }
    QString name() const { return chat_["name"].toString(); }
    QString avatar() const { return chat_["avatar"].toString(); }
    QString detail() const;
    bool calls() const;
    bool loading() const { return loading_; }
    bool stoppable() const;
    bool more() const { return paging_.more(); }
    QVariantMap reply() const { return reply_; }
    QString draft() const { return draft_; }
    void setDraft(const QString &draft) { draft_ = draft; }

    void show(const QJsonObject &chat);
    void close();
    // Loads the conversation on screen again, after the daemon was out of
    // reach: its events were missed. What is being written stays.
    void reload();

    // `asked` tells a page the user scrolls for from one that is loaded to
    // fill the screen: only the first says why it failed. While the second is
    // on its way, or rests after a failure, the user can make it the first.
    Q_INVOKABLE void loadOlder(bool asked);
    // Whether something is being written, for the other side to see.
    Q_INVOKABLE void writing(bool active);
    Q_INVOKABLE void replyTo(const QString &message);
    // One the daemon does not take comes back in `returned`.
    Q_INVOKABLE void sendText(const QString &body);
    // The text of the entry with the messages in it that `returned` tells of.
    // All that came back stand first, in the order they were sent, and after
    // them what was written since.
    Q_INVOKABLE QString restored(const QString &written);
    // To the conversation it was chosen in, whichever is on screen by now.
    Q_INVOKABLE void sendFile(const QUrl &file, const QString &account, const QString &chat);
    Q_INVOKABLE void sendSticker(const QString &sticker);
    // One the daemon does not take comes back in `recordingRefused`.
    void sendRecording(const QString &account, const QString &chat, const QJsonObject &media);
    Q_INVOKABLE void call(bool video);
    // The user touched the media of a message: it opens, or it is asked for,
    // or it is no longer. A video and a file open when they come, if nothing
    // else happened meanwhile.
    Q_INVOKABLE void touch(const QString &message);
    // Asks for the file of a message, without a word when it does not come:
    // what shows it says so.
    Q_INVOKABLE void fetch(const QString &message);
    // The file of a message is being played or looked at: the daemon counts
    // its age from now on.
    Q_INVOKABLE void use(const QString &message);
    void use(const ChatKey &of, const QString &message);
    // Asks for the file of a message of any conversation. `done` gets what went
    // wrong, or nothing.
    void bring(const ChatKey &of, const QString &message, const std::function<void(const QString &error)> &done);
    // A message of the conversation on screen and those after it, in their
    // order.
    QList<QJsonObject> since(const QString &message) const;
    // Shows a message of the conversation, now or as soon as it is loaded:
    // `reached` tells where it is.
    Q_INVOKABLE void reach(const QString &message);
    // {who, when, text}: what a viewer says about a message.
    QVariantMap about(const QString &message) const;
    // The place a picture of a message takes; see `media::box`.
    Q_INVOKABLE QSize box(int width, int height, bool wide) const { return media::box({width, height}, wide); }
    Q_INVOKABLE void react(const QString &message, const QString &emoji);
    Q_INVOKABLE void saveSticker(const QString &message, const QString &network);
    // {text, mine, keep: [{network, title, icon}]}: what the menu of a
    // message offers beyond replying.
    Q_INVOKABLE QVariantMap menuOf(const QString &message) const;

Q_SIGNALS:
    void chatChanged();
    // Another conversation is on screen, none is, or the same one was loaded
    // again. The last leaves the composer and a recording alone.
    void opened();
    void closed();
    void reloaded();
    void headerChanged();
    void loadingChanged();
    void stoppableChanged();
    void replyChanged();
    // The user chose a message to reply to.
    void replying();
    // Older messages are in; there may be room on screen for more. `asked` as
    // in `loadOlder`: what follows the user's request is the user's too.
    void paged(bool asked);
    // The user sent something: show the end of the list.
    void sent();
    // Texts that were not sent belong in the entry again: see `restored`.
    void returned();
    void recordingRefused(const QString &account, const QString &chat, const QJsonObject &media);
    // Media is to be shown: in the viewer, or by the program for such files.
    // `late` when it was touched a while ago and only now is here.
    void viewerWanted(const QString &message, bool late);
    void fileWanted(const QString &path, bool late);
    // The message asked for in `reach` is at this row.
    void reached(int row, const QString &message);
    // Something arrived from the other side.
    void received();
    void toast(const QString &text);

private:
    struct Item {
        QJsonObject message;
        // It is sorted by this one: a change of the message does not move it.
        qint64 time = 0;
        // Of the picture, as it is known before it is here; empty when
        // nobody knows.
        QSize size;
        // Whether the file that is here can be drawn. True until then.
        bool drawable = true;
        bool animated = false;
        // Whether its file is really there: the cache may have been emptied.
        bool here = false;
    };
    struct Unsent {
        // Goes up with every text that is sent.
        int turn;
        QString body;
        QVariantMap reply;
    };
    struct Draft {
        QString text;
        QVariantMap reply;
        QList<Unsent> returned;
    };
    int find(const QString &id) const;
    QList<qint64> times() const;
    int put(const QJsonObject &message, const std::function<int(const QList<qint64> &)> &place);
    void apply(const QJsonObject &event);
    void clear();
    void leave();
    void loadNewest(bool again);
    void take(const QString &id);
    static Item itemOf(const QJsonObject &message);
    void lookAgain();
    media::State stateOf(const Item &item) const;
    void ask(const QString &message, bool said);
    void present(const Item &item, bool late);
    void changedAt(int row, const QList<int> &roles = {});
    void setLoading(bool loading);
    void lookFor();
    void page(const QJsonArray &messages);
    void rest(int ms, bool good, bool again);
    void takeOver();
    void complain(const QString &error);
    void deliver(const QJsonObject &request, const std::function<void(const QString &error)> &refused);
    void sendMedia(const ChatKey &to, const QJsonObject &media, const std::function<void()> &refused);
    void giveBack(const ChatKey &key, const QList<Unsent> &unsent);
    static void sort(QList<Unsent> &unsent);
    static QString textOf(const QList<Unsent> &unsent);
    QJsonObject requestOf(const char *method) const;

    Link *link_;
    Accounts *accounts_;
    Transfers *transfers_;
    QJsonObject chat_;
    QList<Item> items_;
    QStringList typing_;
    QVariantMap reply_;
    // The messages whose file was asked for and has no answer yet, and those
    // whose answer was an error.
    QSet<QString> asking_, refused_;
    // The one that opens when it comes.
    QString expected_;
    // The one asked for in `reach`, and how many pages it is still looked for
    // in.
    QString sought_;
    int pages_ = 0;
    Paging paging_;
    // Runs after every request for older messages, still as `loading_`: until
    // it ends no other is made.
    QTimer rest_;
    // Whether the last request is the user's, how it went, and whether it is
    // made again after the rest.
    bool asked_ = false, good_ = false, again_ = false;
    // The last failure of older messages that was said: the same one is said
    // once. And the one of this rest, when the user does not know of it.
    QString failure_, unsaid_;
    // What the daemon reports while the newest messages are on their way.
    QList<QJsonObject> early_;
    // Texts that were not sent, of conversations that were left meanwhile.
    QHash<ChatKey, QList<Unsent>> unsent_;
    // Those of the one on screen: on their way to the entry, and in it.
    QList<Unsent> returning_, returned_;
    QString draft_;
    // Of the conversations that were left.
    QHash<ChatKey, Draft> drafts_;
    int turn_ = 0;
    bool opening_ = false, loading_ = false, writing_ = false;
    // Goes up with every change of chat and with every time it is loaded
    // again, so late replies are dropped.
    int generation_ = 0;
};
