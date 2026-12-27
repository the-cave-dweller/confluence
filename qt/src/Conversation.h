// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Rights.h"
#include "Album.h"
#include "ChatList.h"
#include "Drafts.h"
#include "Explain.h"
#include "Head.h"
#include "Media.h"
#include "MessageMenu.h"
#include "Paging.h"
#include "Places.h"
#include "Previews.h"
#include "Senders.h"

#include <QAbstractListModel>
#include <QSet>
#include <QSize>
#include <QTimer>
#include <QVariantList>
#include <functional>
#include <memory>
#include <optional>

class Accounts;
class Link;
class Transfers;

// `Chat` in QML: the conversation on screen. As a model it lists its
// messages, the newest first, for a list that grows upwards. Those of an album
// that follow one another are shown together, in the row of the first of them:
// that one speaks for all, and has `parts`. The others have `joined`, and no
// height.
class Conversation : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(bool open READ isOpen NOTIFY chatChanged)
    Q_PROPERTY(QString account READ account NOTIFY chatChanged)
    Q_PROPERTY(QString chat READ chat NOTIFY chatChanged)
    Q_PROPERTY(QString name READ name NOTIFY headerChanged)
    Q_PROPERTY(QString avatar READ avatar NOTIFY headerChanged)
    // The line under the name, and its tone: `plain`, `lively` or `trouble`.
    Q_PROPERTY(QString detail READ detail NOTIFY headerChanged)
    Q_PROPERTY(QString detailTone READ detailTone NOTIFY headerChanged)
    Q_PROPERTY(bool calls READ calls NOTIFY headerChanged)
    Q_PROPERTY(bool loading READ loading NOTIFY loadingChanged)
    Q_PROPERTY(bool more READ more NOTIFY loadingChanged)
    // What it says besides its messages: `loading`, `failed`, `empty` or
    // nothing. And whether there are none before those that are here.
    Q_PROPERTY(QString says READ says NOTIFY saysChanged)
    Q_PROPERTY(bool begins READ begins NOTIFY saysChanged)
    // Whether the list is near its start, or has nothing to scroll.
    Q_PROPERTY(bool nearStart MEMBER nearStart_ WRITE setNearStart NOTIFY saysChanged)
    // Whether a download can be stopped.
    Q_PROPERTY(bool stoppable READ stoppable NOTIFY stoppableChanged)
    // Whether a message to go to is being looked for in older pages.
    Q_PROPERTY(bool hunting READ hunting NOTIFY huntingChanged)
    // What the daemon offers for the whole conversation.
    Q_PROPERTY(bool searchable READ searchable NOTIFY stoppableChanged)
    Q_PROPERTY(bool keepable READ keepable NOTIFY stoppableChanged)
    // Whether its media are never deleted by age.
    Q_PROPERTY(bool keepMedia READ keepMedia NOTIFY headerChanged)
    // Whether somebody is writing in it.
    Q_PROPERTY(bool written READ written NOTIFY headerChanged)
    // Whether something can be written in it: not in a group that was left.
    Q_PROPERTY(bool writes READ writes NOTIFY headerChanged)
    // Only text goes to it.
    Q_PROPERTY(bool textOnly READ textOnly NOTIFY headerChanged)
    // Whether what others sent has their faces beside it. In a channel all comes
    // from the same one, which the header shows.
    Q_PROPERTY(bool faces READ faces NOTIFY headerChanged)
    // Whether the links on screen are to be told of: see `seen`.
    Q_PROPERTY(bool previews READ previews NOTIFY previewsChanged)
    // {id, who, what, message} of the message being replied to, the last as it
    // was told of; or empty.
    Q_PROPERTY(QVariantMap reply READ reply NOTIFY replyChanged)
    // Whether the entry has the text of a message that is being changed, and
    // {who, what, picture, color} for the line over it: of that message or of
    // `reply`. The colour is that of who wrote it, -1 for the user.
    Q_PROPERTY(bool editing READ editing NOTIFY replyChanged)
    Q_PROPERTY(QVariantMap bar READ bar NOTIFY replyChanged)
    // What stands in the entry. It stays with its conversation when another is
    // opened: at `opened`, the entry shows the draft of the new one.
    Q_PROPERTY(QString draft READ draft WRITE setDraft)

public:
    enum Role {
        IdRole = Qt::UserRole + 1, KindRole, OutgoingRole, BodyRole, SenderRole, TimeRole, DayRole, StatusRole, EditedRole, ReactionsRole,
        // Of the message it answers, and the one a tap on that goes to, if any.
        QuotedRole, QuoteWhoRole, QuoteWhatRole, QuotePictureRole, QuoteLeadsRole,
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
        // Why it was not sent, when the network says so, whether it can be
        // tried again, and what one that waits waits for.
        ProblemRole, RetryRole, WaitRole,
        // Whether its file is on its way out, and whether what is on its way
        // can be stopped.
        UploadRole, StoppableRole,
        // How good the copy of a picture is that is here or can be had:
        // `standard`, `hd` or `original`; empty when nobody knows.
        QualityRole,
        // Of an album: its messages in their order, each with what a role says
        // of it alone, by its name. And whether it is shown with one before it.
        PartsRole, JoinedRole,
        // Whether the messages begin with it that were not read yet.
        NewsRole,
        // Whether it has a menu, and whether it can be answered.
        MenuRole, AnswerRole,
        // Its place among the bubbles that one person sent one after the other:
        // `single`, `first`, `middle` or `last`. The picture of that person, if
        // the network tells, and the number of their colour, which is -1 for
        // the user. The same number of who wrote what it answers, as far as
        // that is known.
        PlaceRole, FaceRole, SenderColorRole, QuoteColorRole,
        // Whether it says what became of it though it is not the last of those:
        // it is something else than of that one.
        OddRole,
        // {link, site, title, description, picture, width, height}: what the
        // first link in it leads to, once that is known and wanted.
        CardRole,
    };

    // A message as it is shown.
    struct Item {
        QJsonObject message;
        Place place;
        // Of the picture, as it is known before it is here; empty when
        // nobody knows.
        QSize size;
        // Whether the file that is here can be drawn. True until then.
        bool drawable = true;
        bool animated = false;
        // Whether its file is really there: the cache may have been emptied.
        bool here = false;
    };
    static Item itemOf(const QJsonObject &message);

    Conversation(Link *link, Accounts *accounts, ChatList *chats, Transfers *transfers, QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    bool isOpen() const { return !chat_.isEmpty(); }
    // Whether this is the one on screen, by the id it has or one that it had.
    Q_INVOKABLE bool is(const QString &account, const QString &chat) const { return is(ChatKey(account, chat)); }
    bool is(const ChatKey &one) const { return isOpen() && calledNow(one) == key(); }
    ChatKey calledNow(const ChatKey &one) const { return chats_->calledNow(one); }
    ChatKey key() const { return {account(), chat()}; }
    QString account() const { return chat_["account"].toString(); }
    QString chat() const { return chat_["id"].toString(); }
    QString name() const { return chat_["name"].toString(); }
    QString avatar() const { return chat_["avatar"].toString(); }
    head::Status status() const;
    QString detail() const { return status().text; }
    QString detailTone() const { return status().name(); }
    bool calls() const;
    bool loading() const { return loading_; }
    bool stoppable() const;
    // Nobody can scroll an empty list, and it does not ask without end.
    bool more() const { return items_.isEmpty() ? places::goesOn(paging_.source(), fruitless_) : paging_.more(); }
    QString says() const;
    bool begins() const { return begins_; }
    void setNearStart(bool near);
    bool hunting() const { return !hunt_.id().isEmpty(); }
    bool searchable() const;
    bool keepable() const;
    bool keepMedia() const { return chat_["keep_media"].toBool(); }
    bool writes() const { return !hasLeft(chat_); }
    bool textOnly() const { return rights::textOnly(chat_); }
    bool answers() const { return writes() && !textOnly(); }
    bool written() const { return !typing_.isEmpty(); }
    bool faces() const { return chat_["kind"].toString() == QLatin1String("group"); }
    bool previews() const;
    // Whether the user wants to see what links lead to. The sites learn of it.
    void wantPreviews(bool wanted);
    // These messages are on screen, and the list rests: the daemon is asked for
    // what is not known of their links.
    Q_INVOKABLE void seen(const QStringList &messages);
    const QJsonObject &raw() const { return chat_; }
    // What the daemon answers to `chat_details` for it, and empty before that.
    const QJsonObject &details() const { return details_; }
    // Asks for them: when it is opened, and after something of them changed.
    void askDetails();
    QVariantMap reply() const { return reply_; }
    bool editing() const { return editing_.has_value(); }
    QVariantMap bar() const;
    QString draft() const { return draft_; }
    void setDraft(const QString &draft);

    // Has a file keep what waits to be sent in every chat, and takes up what is
    // in it. Without one that lasts as long as the program.
    void keepDraftsIn(const QString &path);
    bool keepsDrafts() const { return file_.has_value(); }
    // Puts all of that in the file now, instead of when it rests.
    void writeDrafts();
    // How long nothing has changed before it goes in the file. Tests shorten it.
    static inline int quietMs = 1'000;
    // The voice message that waits in a chat, or that none does when it is
    // empty.
    void holdRecording(const ChatKey &key, const QJsonObject &media);

    void show(const QJsonObject &chat);
    void close();
    // It goes out of sight, and is still the one that is open; and it is in
    // sight again, with so many messages that came meanwhile.
    void outOfSight();
    void comeBack(int unread);
    // Loads the conversation on screen again, after the daemon was out of
    // reach: its events were missed. What is being written stays.
    void reload();

    // `asked` tells a page the user scrolls for from one that is loaded to
    // fill the screen: only the first says why it failed. While the second is
    // on its way, or rests after a failure, the user can make it the first.
    Q_INVOKABLE void loadOlder(bool asked);
    // Asks again for what could not be loaded, because the user wants it.
    Q_INVOKABLE void tryAgain();
    // Whether something is being written, for the other side to see.
    Q_INVOKABLE void writing(bool active);
    Q_INVOKABLE void replyTo(const QString &message);
    // Has the entry change the text of a message. What was being written comes
    // back afterwards.
    Q_INVOKABLE void edit(const QString &message);
    // The same with the last of the user's own that can be changed.
    Q_INVOKABLE void editLast();
    // Closes the line over the entry: nothing is replied to, or the message
    // that was being changed stays as it is.
    Q_INVOKABLE void leaveBar();
    // One the daemon does not take comes back in `returned`. While a message is
    // being changed, this is its new text.
    Q_INVOKABLE void sendText(const QString &body);
    // The text of the entry with the messages in it that `returned` tells of.
    // All that came back stand first, in the order they were sent, and after
    // them what was written since.
    Q_INVOKABLE QString restored(const QString &written);
    Q_INVOKABLE void sendSticker(const QString &sticker);
    // One the daemon does not take comes back in `recordingRefused`.
    void sendRecording(const QString &account, const QString &chat, const QJsonObject &media);
    // Hands a request that sends something to the daemon. `done` gets what went
    // wrong, or nothing.
    void deliver(const QJsonObject &request, const std::function<void(const QString &error)> &done);
    // The message something for a conversation answers, which is not answered
    // any more after that. Empty when that one is not on screen.
    QVariantMap takeReply(const ChatKey &of);
    // Whether it is the one that is being replied to.
    bool isAnswered(const QString &message) const;
    // What answered it was not sent: it is replied to again, unless the user
    // went on to something else.
    void replyAgain(const ChatKey &of, const QVariantMap &reply);
    // What something for a conversation is to answer, chosen a while ago, by the
    // id that message has now. Empty when the conversation has another id since
    // then and the message is not on the list.
    QVariantMap replyNow(const ChatKey &of, const QVariantMap &reply) const;
    // The id to give media that answer a message; null where the network or the
    // daemon has no such thing.
    QJsonValue quotable(const QString &account, const QVariantMap &reply) const;
    // A voice message is being recorded for the conversation on screen, or no
    // longer: the other side sees it.
    void recording(bool active);
    Q_INVOKABLE void call(bool video);
    // The user touched the media of a message: it opens, or it is asked for,
    // or it is no longer. A video and a file open when they come, if nothing
    // else happened meanwhile.
    Q_INVOKABLE void touch(const QString &message);
    // The same for the file of a message that may not be loaded, and does not
    // open.
    void touch(const Item &item);
    // Asks for the file of a message, without a word when it does not come:
    // what shows it says so.
    Q_INVOKABLE void fetch(const QString &message);
    // The file of a message is being played or looked at: the daemon counts
    // its age from now on.
    Q_INVOKABLE void use(const QString &message);
    void use(const ChatKey &of, const QString &message);
    // Asks for the file of a message of any conversation. `done` gets what went
    // wrong, or nothing.
    // One that the daemon lets go of as the conversation gets another id is
    // asked for again there.
    void bring(const ChatKey &of, const QString &message, const std::function<void(const QString &error)> &done);
    // How long a download that ended by itself waits for that. Tests shorten it.
    static inline int renameMs = 3'000;
    // A message of the conversation on screen and those after it, in their
    // order.
    QList<QJsonObject> since(const QString &message) const;
    // Shows a message of the conversation, now or as soon as it is loaded:
    // `reached` tells where it is.
    Q_INVOKABLE void reach(const QString &message);
    // The day of the message in a row, as the line over the first one of it says.
    Q_INVOKABLE QString dayAt(int row) const;
    // Which day it is, by which the others are told. Tests take another one.
    static inline QDate (*today)() = &QDate::currentDate;
    // Tells the days anew if it is another one than when they were told. That is
    // done at midnight, and has to be when the user comes back: a phone that
    // slept meanwhile did not count the hours.
    void refreshDays();
    // {who, when, text}: what a viewer says about a message.
    QVariantMap about(const QJsonObject &message) const;
    // What a role says of a message of this conversation, loaded or not. The
    // one of its day needs the message before it, and is empty here.
    QVariant look(const Item &item, int role) const;
    const QList<Item> &items() const { return items_; }
    // Opens what is here: in the viewer, or with the program for such files.
    void present(const Item &item, bool late);
    // Has what is on its way stop, if it can.
    void stopFile(const Item &item);
    // The place a picture of a message takes; see `media::box`.
    Q_INVOKABLE QSize box(int width, int height, bool wide) const { return media::box({width, height}, wide); }
    // {height, cells: [{x, y, w, h, more, corners}]}: the places of the pictures
    // of an album; see `album::layout`.
    Q_INVOKABLE QVariantMap grid(int pictures, int width, int own) const;
    // Everything below names a message of the conversation on screen, loaded or
    // not. One that was sent while its menu was open is the one that took its
    // place.
    //
    // Gives a reaction, or takes it back when it is given already.
    Q_INVOKABLE void react(const QString &message, const QString &emoji);
    Q_INVOKABLE void saveSticker(const QString &message, const QString &network);
    // Sends one again that did not leave. `asFile`: a voice message as an audio
    // file.
    Q_INVOKABLE void resend(const QString &message, bool asFile);
    Q_INVOKABLE void remove(const QString &message, bool forEveryone);
    // Takes the file of a message off this device. The message stays.
    Q_INVOKABLE void dropFile(const QString &message);
    // Copies a file to where the user chose.
    Q_INVOKABLE void saveCopy(const QString &from, const QUrl &to);
    // To another conversation, whichever is on screen by now.
    Q_INVOKABLE void forward(const QString &account, const QString &chat, const QString &message, const QString &toAccount, const QString &toChat);
    Q_INVOKABLE void setKeepMedia(bool keep);
    // What the menu of a message offers: {account, chat, message,
    // entries: [{name, text, icon}], reacts, mine: the emoji given, text, path,
    // copyName, line, everyone, atOnce, details: [{name, value}],
    // keep: [{network, title, icon}]}.
    Q_INVOKABLE QVariantMap menuOf(const QString &message) const;
    QVariantMap menuOf(const QJsonObject &message) const;

Q_SIGNALS:
    void chatChanged();
    // Another conversation is on screen, none is, or the same one was loaded
    // again. The last leaves the composer and a recording alone.
    void opened();
    void closed();
    void reloaded();
    // A conversation, on screen or not, goes on under another id. When it is
    // this one its messages, which may go by others too, are asked for again,
    // and `followed` says that they are in: nothing else changed.
    void renamed(const ChatKey &old, const ChatKey &now);
    void followed();
    // What the daemon would have reported of messages that have another id
    // since then.
    void renumbered(const QJsonObject &event);
    void headerChanged();
    void detailsChanged();
    void previewsChanged();
    // Nothing is known of who is there, and the daemon does not say.
    void detailsFailed(const QString &error);
    // The user is not in the group any more.
    void left();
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
    // The entry is to have this text: of a message to be changed, or what was
    // there before.
    void rewritten(const QString &text);
    void recordingRefused(const QString &account, const QString &chat, const QJsonObject &media);
    // Media is to be shown: in the viewer, or by the program for such files.
    // `late` when it was touched a while ago and only now is here.
    void viewerWanted(const QString &message, bool late);
    void fileWanted(const QString &path, bool late);
    // The message asked for in `reach` is at this row.
    void reached(int row, const QString &message);
    // Something arrived from the other side.
    void received();
    // The same of one message, which is the last one now.
    void came();
    // Up to three messages came at the end while the conversation was on screen,
    // or somebody sent them there. These rows have a new bubble; what joined an
    // album has none.
    void arrived(const QList<int> &rows);
    // Messages that were not read yet begin at this row.
    void newsFound(int row);
    // They begin further back than was known when that was told: at this row.
    void newsMoved(int row);
    void saysChanged();
    // A voice message was left in a chat when the program ended the last time.
    void recordingKept(const QString &account, const QString &chat, const QJsonObject &media);
    // A chat with something waiting in it is not there any more.
    void draftDropped(const ChatKey &key);
    void huntingChanged();
    // What there is to show of the file of a message changed; of any of them,
    // when it names none.
    void fileChanged(const QString &message);
    // What `dropFile` was asked for is done.
    void fileDropped(const QString &message);
    void toast(const QString &text);
    // `again` asks for it once more, and is nothing when that would not help.
    void failed(const QString &text, const Again &again);

private:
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
        // A message that was being changed, and the text it had by then.
        QJsonObject edit;
        QString edited;
    };
    // A message whose text is being changed in the entry.
    struct Editing {
        QJsonObject message;
        // What was being written before.
        QString before;
    };
    // A file that was asked for.
    struct Fetch {
        ChatKey of;
        QString message;
        std::function<void(const QString &)> done;
        // Whether the user stopped it, or the daemon did by itself.
        bool stopped = false, ended = false;
    };
    // How far the messages of a conversation that goes by another id are in.
    struct Merging {
        // Those that came, by the ids they have now, and the time of the oldest
        // of them.
        QSet<QString> there;
        std::optional<qint64> oldest;
        // How many more it may be.
        int left;
    };
    // What a message says of its reactions, each with the message that a tap on
    // it is about, if that can have one.
    static QVariantList reactionsOf(const QJsonArray &reactions, const QList<QJsonObject> &parts);
    // The captions of an album, by where they go.
    album::Captions captionsOf(const album::Run &run) const;
    // It is known who is there, or nobody is any more.
    void setDetails(const QJsonObject &details);
    // What messages call somebody of this name, as far as they wrote here or are
    // known to be in the chat; empty otherwise.
    QString senderNamed(const QString &name) const;
    // What messages call who wrote the one that this one answers. Nothing when
    // that is the user, or nobody knows.
    std::optional<QString> quotedSender(const QJsonObject &message) const;
    void cameOf(const QString &link, const QJsonObject &preview);
    int find(const QString &id) const;
    // The row that shows a message, which is that of its album; -1 without one.
    int shownAt(const QString &id) const;
    // The row of the message, or of the one that took its place, and its id.
    int now(const QString &id) const;
    QString nameNow(const QString &id) const;
    QJsonObject features(const QString &account) const;
    bool put(const QJsonObject &message, const rows::Way &way);
    void apply(const QJsonObject &event, bool live = true);
    QString pendingOf(const QJsonObject &message) const;
    void clear();
    void leave();
    // Why the newest messages are asked for: the conversation is opened, its
    // events were missed, or it has another id now.
    enum class Load { Open, Again, Follow };
    void loadNewest(Load why);
    void loaded(const QString &error, bool few, Load why);
    static bool hasLeft(const QJsonObject &chat) { return chat["membership"].toString() == QLatin1String("left"); }
    void heed(const QJsonObject &chat);
    // Works out what is said besides the messages.
    void say();
    bool markNew();
    // The same when older messages came, which may be new as well.
    void markFurther();
    void setMark(const QString &id);
    void dropMark();
    void follow(const ChatKey &old, const ChatKey &now);
    void moveDraft(const ChatKey &old, const ChatKey &now);
    void mergeNext(const Merging &before);
    void merge(const QJsonArray &messages, QSet<QString> &there);
    void seek(const ChatKey &key);
    void lookUp(const ChatKey &key, const QJsonObject &was);
    void checkAbout();
    void found(const ChatKey &key, const QJsonObject &was, const QJsonObject &now);
    void bringAgain();
    void finish(const std::shared_ptr<Fetch> &fetch, const QString &error);
    void take(const QString &id);
    void lookAgain();
    void toldOf(const QString &message);
    void count();
    media::State stateOf(const Item &item) const;
    void ask(const QString &message, bool said);
    void changedAt(int row, const QList<int> &roles = {});
    // The rows that share a bubble with one.
    album::Run runOf(int row) const;
    QList<QJsonObject> partsOf(const album::Run &run) const;
    // A message came to a row, left it or is another now: it may join the ones
    // beside it, or have parted them. That goes for a bubble as well as for what
    // one person sent in a row.
    void regroup(int row);
    // The bubbles around a row may have another place among those that belong
    // together.
    void placeAgain(int row);
    // The row under the line that says where the new ones begin; -1 without one.
    int stripAt() const;
    senders::Place placeOf(const album::Run &run) const;
    // What became of all that is in a bubble.
    QString statusOf(const album::Run &run) const;
    void setLoading(bool loading);
    void lookFor();
    void page(const QJsonArray &messages);
    void rest(int ms, bool good, bool again);
    void takeOver();
    void endHunt();
    void startEdit(const QJsonObject &message, const QString &text);
    QJsonObject stopEdit();
    void sendEdit(const QString &body);
    void leaveEditOf(const QString &message);
    void keepDrafts(const QJsonObject &event);
    void freeEdit(const ChatKey &key, Draft &draft);
    // What waits in a chat, whether it is on screen or not.
    Kept waitingIn(const ChatKey &key) const;
    QList<ChatKey> waiting() const;
    // Something that waits in it is another now.
    void note(const ChatKey &key);
    void forgetDraft(const ChatKey &key);
    void dropLost();
    void startOver(const ChatKey &key);
    // What the network and the state of a message let be done with it.
    menu::Gates gatesOf(const QJsonObject &message) const;
    // Asks for something that shows by itself once it is done. `action` is the
    // sentence for what was not done, see `explain`.
    void act(const QJsonObject &request, const QString &action);
    void giveBack(const ChatKey &key, const QList<Unsent> &unsent);
    static void sort(QList<Unsent> &unsent);
    static QString textOf(const QList<Unsent> &unsent);
    QJsonObject requestOf(const char *method) const;

    Link *link_;
    Accounts *accounts_;
    ChatList *chats_;
    Transfers *transfers_;
    QJsonObject chat_;
    QList<Item> items_;
    QStringList typing_, recording_;
    QVariantMap reply_;
    std::optional<Editing> editing_;
    // The messages whose file was asked for and has no answer yet, and those
    // whose answer was an error.
    QSet<QString> asking_, refused_;
    // Of any conversation, until it is known what came of them.
    QList<std::shared_ptr<Fetch>> fetches_;
    // The one that opens when it comes.
    QString expected_;
    // The one asked for in `reach`.
    Hunt hunt_;
    Paging paging_;
    // Runs after every request for older messages, still as `loading_`: until
    // it ends no other is made.
    QTimer rest_;
    // Whether the last request is the user's, how it went, and whether it is
    // made again after the rest.
    bool asked_ = false, good_ = false, again_ = false;
    // Whether messages are on their way, and whether the last ones that were
    // asked for did not come.
    bool fetching_ = false, failed_ = false;
    // Whether the newest ones may be missing on the list, as they did not come
    // when they were asked for again.
    bool behind_ = false;
    // Pages of the network that brought nothing to an empty list.
    int fruitless_ = 0;
    // Whether something is waited for, and what runs until that has taken its
    // time.
    bool waiting_ = false;
    QTimer late_;
    places::Says says_ = places::Says::Nothing;
    bool begins_ = false, nearStart_ = true;
    // The first message that was not read yet, and how many of those are still
    // to be found further back. Before the first page came, all of them are.
    QString marked_;
    int unread_ = 0;
    // While nothing of the conversation was stored, the time of the last message
    // it had when it was opened. Up to there none that comes is a new one.
    qint64 known_ = 0;
    // What the network says of who is there, once it did, and which question it
    // answers: the last one says how it is now. And the files of their pictures,
    // by what messages call them.
    QJsonObject details_;
    int inquiry_ = 0;
    QHash<QString, QString> faces_;
    // Of the links of every conversation.
    Previews previews_;
    // What the daemon reports while the newest messages are on their way.
    QList<QJsonObject> early_;
    // Texts that were not sent, of conversations that were left meanwhile.
    QHash<ChatKey, QList<Unsent>> unsent_;
    // Those of the one on screen: on their way to the entry, and in it.
    QList<Unsent> returning_, returned_;
    QString draft_;
    // Of the conversations that were left.
    QHash<ChatKey, Draft> drafts_;
    // The voice messages that wait, of all of them.
    QHash<ChatKey, QJsonObject> recordings_;
    std::optional<DraftFile> file_;
    // Runs from the last change until that is in the file.
    QTimer quiet_;
    int turn_ = 0;
    // Runs while a message on the list waits for some seconds to pass.
    QTimer countdown_;
    // The day by which the others were told, and what runs until it ends.
    QDate told_;
    QTimer midnight_;
    // Where a voice message is being recorded, and what says it again: what the
    // other side shows of it goes by itself after a few seconds.
    ChatKey recordingIn_;
    QTimer notice_;
    bool opening_ = false, loading_ = false, writing_ = false;
    // Goes up with every change of chat and with every time it is loaded
    // again, so late replies are dropped.
    int generation_ = 0;
};
