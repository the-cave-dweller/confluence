// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"

#include <QQuickItem>
#include <QUrl>
#include <memory>
#include <optional>

class Conversation;
class QImage;
class QMimeData;
class Settings;

// Files that are about to be sent, as far as it can be told without a screen.
namespace outgoing {

struct Item {
    QString path;
    // `image`, `video`, `audio` or `file`.
    QString kind;
    QString mime;
    qint64 size = 0;
    // It is what every network takes for a voice message already.
    bool voice = false;
    // A picture that was pasted: its file was made here, and goes with it.
    bool made = false;

    bool looks() const { return kind == QLatin1String("image") || kind == QLatin1String("video"); }
};

// Nothing for what is not a file that can be read, a folder first of all.
std::optional<Item> itemOf(const QString &path);
QString kindOf(const QString &mime);
// Whether the beginning of a file is that of a sound of one channel in
// Ogg/Opus, which needs no conversion to be a voice message.
bool isVoice(const QByteArray &head);

// In which form files leave, as the switches say: pictures and videos as they
// are, as files, and sounds as voice messages.
struct Form {
    bool asFile = false, asVoice = false;
};
QString leavesAs(const QString &kind, const Form &form);
// Whether the sounds among these can leave as voice messages. `converts`: the
// daemon has a program that makes them so.
bool canBeVoice(const QList<Item> &items, bool converts);

// The next thing to send: words by themselves, or a file.
struct Step {
    QString text;
    QJsonObject media;
};
// What leaves next: the first file, with the words that were written. Not every
// network carries words with a sound, so there they go before it.
Step step(const Item &item, const QString &words, const Form &form);

// What is taken of something that was copied or dropped.
enum class Take { Nothing, Files, Picture, Text };
// Chooses among a list of files, a picture and a text. `files` is whether any
// in the list is a file of this device: the address of a page, or of a picture
// in it, comes as a list of files too.
Take take(std::optional<bool> files, bool picture, bool text);

} // namespace outgoing

// `Outgoing` in QML: a look at files before they are sent. As a model it lists
// them. Nothing in here is lost when the daemon does not take it: what is left
// is offered again.
class Outgoing : public QAbstractListModel
{
    Q_OBJECT
    // The conversation they go to, by its name.
    Q_PROPERTY(QString name READ name NOTIFY changed)
    Q_PROPERTY(int count READ count NOTIFY changed)
    // Whether there are pictures or videos, and sounds, among them.
    Q_PROPERTY(bool looks READ looks NOTIFY changed)
    Q_PROPERTY(bool sounds READ sounds NOTIFY changed)
    Q_PROPERTY(bool voiceAllowed READ voiceAllowed NOTIFY changed)
    Q_PROPERTY(bool asFile READ asFile WRITE setAsFile NOTIFY changed)
    Q_PROPERTY(bool asVoice READ asVoice WRITE setAsVoice NOTIFY changed)
    // What goes with them.
    Q_PROPERTY(QString words READ words WRITE setWords NOTIFY changed)
public:
    enum Role { PathRole = Qt::UserRole + 1, NameRole, SizeRole, KindRole, IconRole };

    Outgoing(Conversation *chat, Settings *settings, Link *link, QObject *parent = nullptr);
    ~Outgoing() override;

    // The conversation on screen and what is replied to there, for files that
    // are chosen now and sent when another may be on screen.
    Q_INVOKABLE QVariantMap here() const;
    // Shows them before they are sent. `asFiles`: pictures leave as files
    // unless the user says otherwise.
    Q_INVOKABLE void offer(const QVariantMap &to, const QList<QUrl> &files, bool asFiles);
    // Takes the files or the picture of the clipboard. Returns whether it has
    // any: a mere text is pasted by the entry itself.
    Q_INVOKABLE bool paste();
    // Whether it would find any.
    Q_INVOKABLE bool canPaste() const;
    // Something was dropped on the conversation. A text goes where the user
    // writes. Returns whether anything was taken.
    bool takeAll(const QMimeData *data, bool dropped);

    Q_INVOKABLE void removeAt(int row);
    // Hands the selection to the service.
    Q_INVOKABLE void send();
    // The user does not send them.
    Q_INVOKABLE void drop();

    QString name() const { return now_ ? now_->name : QString(); }
    int count() const { return now_ ? int(now_->items.size()) : 0; }
    bool looks() const;
    bool sounds() const;
    bool voiceAllowed() const;
    bool asFile() const { return now_ && now_->form.asFile; }
    void setAsFile(bool on);
    bool asVoice() const { return now_ && now_->form.asVoice && voiceAllowed(); }
    void setAsVoice(bool on);
    QString words() const { return now_ ? now_->words : QString(); }
    void setWords(const QString &words);

    int rowCount(const QModelIndex &parent = {}) const override { return parent.isValid() ? 0 : count(); }
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

Q_SIGNALS:
    void changed();
    // There is something to look at.
    void offered();
    // A text that was dropped, for the entry.
    void written(const QString &text);
    void toast(const QString &text);

private:
    // What goes to one conversation at a time.
    struct Batch {
        ChatKey to;
        QString name;
        // The first one answers this message, and no other does.
        QVariantMap reply;
        QList<outgoing::Item> items;
        QString localId;
        outgoing::Form form;
        QString words;
    };
    using Held = std::shared_ptr<Batch>;

    static outgoing::Take takeOf(const QMimeData *data);
    static Held batchTo(const QVariantMap &to);
    void show(const Held &batch);
    void takePicture(const Held &batch, const QImage &picture);
    void next(const Held &batch);
    void showWaiting();
    static void discard(const outgoing::Item &item);

    Conversation *chat_;
    Settings *settings_;
    Link *link_;
    // The one that is looked at, and those that came back meanwhile.
    Held now_;
    QList<Held> waiting_;
};

// Where files can be dropped. It lets everything else through to what is under
// it.
class DropSpot : public QQuickItem
{
    Q_OBJECT
    // Something that would be sent when it is dropped here is over it.
    Q_PROPERTY(bool over READ over NOTIFY overChanged)
public:
    explicit DropSpot(QQuickItem *parent = nullptr);
    static void setOutgoing(Outgoing *outgoing) { outgoing_ = outgoing; }
    bool over() const { return over_; }

Q_SIGNALS:
    void overChanged();

protected:
    void dragEnterEvent(QDragEnterEvent *event) override;
    void dragMoveEvent(QDragMoveEvent *event) override;
    void dragLeaveEvent(QDragLeaveEvent *event) override;
    void dropEvent(QDropEvent *event) override;

private:
    void setOver(bool over);

    static Outgoing *outgoing_;
    bool over_ = false;
    // Whether what is over it can be dropped at all.
    bool takes_ = false;
};
