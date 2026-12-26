// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Explain.h"

#include <QJsonObject>
#include <QList>
#include <QObject>
#include <QString>
#include <QStringList>
#include <QVariantMap>
#include <optional>

class Accounts;
class ChatList;
class Link;

// What can be done with a whole chat. What is not possible with one is not in
// there.
namespace chatmenu {

enum class Entry {
    Read,
    Unread,
    Pin,
    Unpin,
    // For a time that is chosen next.
    Mute,
    Unmute,
    Archive,
    Unarchive,
    Clear,
    // The network keeps what is cleared.
    ClearHere,
    Block,
    Unblock,
    Leave,
    DeleteAndLeave,
    Delete,
    DeleteForEveryone,
};
// In their order.
constexpr Entry ALL[]{Entry::Read, Entry::Unread, Entry::Pin, Entry::Unpin, Entry::Mute, Entry::Unmute, Entry::Archive, Entry::Unarchive, Entry::Clear,
    Entry::ClearHere, Entry::Block, Entry::Unblock, Entry::Leave, Entry::DeleteAndLeave, Entry::Delete, Entry::DeleteForEveryone};

// The parts of the daemon that the entries need.
struct Gates {
    bool mute = false, chats = false, acts = false;
};

// The entries of a chat, in their order.
QList<Entry> entries(const QJsonObject &account, const QJsonObject &chat, const Gates &has);

// The name of an entry in QML, what it says and its icon.
QString name(Entry entry);
QString label(Entry entry);
QString icon(Entry entry);
// Whether something is lost by it.
bool loses(Entry entry);

// What the page about a chat has at its end, of the entries of that chat: those
// that lose something, and the way back from blocking somebody. Only from a
// daemon that has them all.
QList<Entry> danger(const QList<Entry> &chat, const Gates &has);

// What the menu of the open conversation has, by name and in its order. `chat`:
// the entries of its chat; `search` and `keep`: whether the daemon can search
// in it, and keep its media; `details`: whether there is a page about it.
QStringList ofOpen(const QList<Entry> &chat, bool search, bool keep, bool details);

// What to ask the daemon for. Nothing for `Mute`, which needs a time.
// `everyone` is the answer to a question that has it.
QJsonObject request(Entry entry, const QJsonObject &chat, bool everyone);

// How long a chat is muted.
enum class Span { Hours8, Week, Always };
constexpr Span SPANS[]{Span::Hours8, Span::Week, Span::Always};
QString label(Span span);
QJsonObject mute(Span span, const QJsonObject &chat, qint64 now);

// What is asked before something is lost.
struct Question {
    QString title, body;
    // The answer that does it.
    QString accept;
    // Something that goes along with it when it is ticked, and what the
    // question says instead while it is; both empty where there is nothing.
    QString tick, ticked;
    bool operator==(const Question &) const = default;
};
// `network` is the name of the network of the chat. Nothing for what can be
// taken back.
std::optional<Question> question(Entry entry, const QJsonObject &account, const QJsonObject &chat, const QString &network);

} // namespace chatmenu

// `ChatActs` in QML: the menu of a chat, and what its entries do. Nothing
// changes before the daemon says so.
class ChatActs : public QObject
{
    Q_OBJECT
public:
    ChatActs(Link *link, Accounts *accounts, ChatList *chats, QObject *parent = nullptr);

    // [{name, text, icon, danger}]; `spans`, [{text}], on the one that needs a
    // time.
    Q_INVOKABLE QVariantList entriesOf(const QString &account, const QString &chat) const;
    // Those of them that the page about the chat has at its end.
    Q_INVOKABLE QVariantList dangerOf(const QString &account, const QString &chat) const;
    // The names of what the menu of the conversation has while the chat is open.
    Q_INVOKABLE QStringList ofOpen(const QString &account, const QString &chat) const;
    // {title, text, action, tick, ticked}, or nothing when it is done at once.
    Q_INVOKABLE QVariantMap questionOf(const QString &account, const QString &chat, const QString &entry) const;
    // Does it with the chat as it is by now, if it can still be done.
    Q_INVOKABLE void run(const QString &account, const QString &chat, const QString &entry, bool everyone = false);
    // `span` is a place among those of the entry.
    Q_INVOKABLE void mute(const QString &account, const QString &chat, int span);

Q_SIGNALS:
    // `again` asks for it once more, and is nothing when that would not help.
    void failed(const QString &text, const Again &again);

private:
    chatmenu::Gates gates() const;
    QList<chatmenu::Entry> entries(const QJsonObject &chat) const;
    static QVariantMap rowOf(chatmenu::Entry entry);
    // The entry of that name, if the chat has it now.
    std::optional<chatmenu::Entry> find(const QJsonObject &chat, const QString &entry) const;
    void ask(const QJsonObject &request);

    Link *link_;
    Accounts *accounts_;
    ChatList *chats_;
};
