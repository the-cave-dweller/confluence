// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QList>
#include <QString>
#include <optional>

// What the store orders messages by: their time, and among those of one time
// the number their network gave them. Of equal ones, the first to arrive is the
// first.
struct Place {
    qint64 time = 0, order = 0;
    auto operator<=>(const Place &) const = default;
};

// Where the messages of a conversation go in its list, which has the newest
// first.
namespace rows {

struct Row {
    QString id;
    Place place;
};

// How a message got here.
struct Way {
    // With a page of the store, or else the daemon reported it just now.
    bool paged = false;
    // The message before it in that page; none for the first one.
    QString after;
};

// What becomes of the row of a message.
struct Put {
    enum What {
        // It has one already, which stays where it is: `to`.
        Stays,
        // Its row is taken out at `from` and put back at `to`, counted without
        // it.
        Moves,
        // It gets one at `to`.
        New,
    };
    What what = New;
    int from = -1, to = 0;
    bool operator==(const Put &) const = default;
};

// Where a message goes among the `rows`. One that is loaded keeps its row, and
// so does one that takes the place of a pending one, `replaces`; the row moves
// when its place is another by now.
Put put(const QList<Row> &rows, const QString &id, Place place, const QString &replaces, const Way &way);

} // namespace rows

// Which part of a conversation is loaded and what to ask for to go on: first
// the daemon's store, then the network. Only the arithmetic, so that it can be
// tested; `Conversation` makes the requests.
class Paging
{
public:
    // Messages fetched from the store at a time.
    static constexpr int PAGE = 40;

    // Who gives the next page of older messages. The network puts it in the
    // store, from where it is read then.
    enum class Source { None, Store, Network };
    Source source() const { return store_ ? Source::Store : network_ ? Source::Network : Source::None; }
    // Whether there may be older messages, and whether the store has them.
    bool more() const { return store_ || network_; }
    bool fromStore() const { return store_; }
    // Time of the oldest message of the loaded part.
    std::optional<qint64> oldest() const { return oldest_; }

    struct Page {
        std::optional<qint64> before;
        int limit;
        bool operator==(const Page &) const = default;
    };
    // What to ask the store for. Several messages can share the time of the
    // oldest one (an album, a burst within one second) and only some of them
    // may be loaded, so the page starts at that time again and is made longer
    // by the `loaded` ones of that time, which come back with it.
    Page next(qsizetype loaded) const;

    // The list goes back to this time by now; to none when it is empty.
    void reaches(std::optional<qint64> time) { oldest_ = time; }
    void storeAnswered(bool more);
    void networkAnswered(bool more);

    // Whether a message the daemon reports lies before the loaded part while
    // the store still has pages. It is left for its page: shown at once it
    // would become the oldest, and paging would jump over all in between.
    bool beyond(qint64 time) const { return store_ && oldest_ && time <= *oldest_; }

    // How long to rest after a request for older messages failed, and whether
    // to ask again by itself then. That it failed does not mean that there is
    // no more: the account may be connecting, or the phone asleep. One the
    // user `asked` for by scrolling can be asked for again the same way. One
    // made on opening a chat with little in it, which cannot be scrolled, is
    // repeated a few times, ever more slowly.
    struct Rest {
        int ms;
        bool again;
        bool operator==(const Rest &) const = default;
    };
    Rest failed(bool asked);
    // The rest after the first failure. Tests shorten it.
    static inline int restMs = 5'000;

private:
    bool store_ = true, network_ = true;
    std::optional<qint64> oldest_;
    int tries_ = 0;
};

// A message to go to, and how much is still looked through for it.
class Hunt
{
public:
    // Older pages looked through.
    static constexpr int PAGES = 20;

    explicit Hunt(const QString &id = {}) : id_(id) {}
    QString id() const { return id_; }

    enum Step {
        // It is loaded.
        Show,
        // An older page is needed.
        Ask,
        GiveUp,
    };
    // What to do now that a page came, or at the start. `here` is whether the
    // message is loaded, `next` who has more.
    Step step(bool here, Paging::Source next);

private:
    QString id_;
    int left_ = PAGES;
    // The last page came from the network and was not read yet.
    bool fetched_ = false;
};

// Going back through a list the daemon gives newest first, a page at a time:
// what was found, and the media of a conversation.
class Back
{
public:
    // Messages in a page of media, and in one of what was found.
    static constexpr int MEDIA = 60, FOUND = 30;

    // The last message received. Several can share its time, so that alone does
    // not say where to go on.
    struct From {
        std::optional<qint64> before;
        QString id;
        bool operator==(const From &) const = default;
    };

    Back() = default;
    // Goes on from a message that is here already, the oldest one.
    Back(qint64 time, const QString &id) : last_{time, id} {}

    // Where to start the next page. Nothing while one is on its way, and after
    // the last one.
    std::optional<From> ask();
    // A page came, which ends with that message; one without any ends it all.
    void took(const std::optional<From> &last, bool more);
    // The page did not come, and can be asked for again.
    void failed() { asking_ = false; }
    void end() { asking_ = false, ended_ = true; }
    // There is nothing older.
    bool ended() const { return ended_; }
    bool asking() const { return asking_; }

private:
    From last_;
    bool ended_ = false, asking_ = false;
};
