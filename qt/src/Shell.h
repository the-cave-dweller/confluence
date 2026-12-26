// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"
#include "Explain.h"
#include "Links.h"

#include <QObject>
#include <QQuickItem>
#include <QQuickWindow>
#include <QUrl>
#include <optional>

class Accounts;
class Calls;
class Conversation;
class Link;
class Settings;

// `App` in QML: what is not a screen's own. It keeps the bridges in step with
// the daemon, tells it which chat is being read, and opens things outside.
class Shell : public QObject
{
    Q_OBJECT
    Q_PROPERTY(QString version READ version CONSTANT)
    // Whether the window can be seen; animations and players rest otherwise.
    Q_PROPERTY(bool visible READ visible NOTIFY visibleChanged)
    // Whether the conversation is on screen: always with two columns.
    Q_PROPERTY(bool chatShown MEMBER chatShown_ WRITE setChatShown NOTIFY chatShownChanged)

public:
    Shell(Link *link, Accounts *accounts, Settings *settings, ChatList *chats, Conversation *chat, Calls *calls, QObject *parent = nullptr);

    QString version() const { return QStringLiteral(CONFLUENCE_VERSION); }
    bool visible() const;
    void setWindow(QQuickWindow *window);
    bool chatShown() const { return chatShown_; }
    void setChatShown(bool shown);
    // For tests: nothing is opened outside the program.
    void setSealed() { sealed_ = true; }
    void present();

    // Shows a chat, or remembers it until the list has arrived. The list goes
    // to where the chat is, when what is chosen there hides it.
    Q_INVOKABLE void openChat(const QString &account, const QString &chat);
    // The same for one that the user picked in the list, which stays as it is.
    Q_INVOKABLE void pickChat(const QString &account, const QString &chat) { show({account, chat}); }
    Q_INVOKABLE void closeChat();
    // Looks for a daemon that did not come up.
    Q_INVOKABLE void tryAgain();
    Q_INVOKABLE void openFile(const QString &path);
    // Lets the user choose the program.
    Q_INVOKABLE void openWith(const QString &path);
    Q_INVOKABLE void openAddress(const QString &address);
    // A text with links, see `links::markup`.
    Q_INVOKABLE static QString linked(const QString &text);
    // Has presses go through an item to what is under it.
    Q_INVOKABLE static void letThrough(QQuickItem *item);
    Q_INVOKABLE void copy(const QString &text);
    Q_INVOKABLE QString picture(const QString &path, int radius) const;
    Q_INVOKABLE QString cover(const QString &path, int radius) const;
    // With a radius for each corner, as `Theme.corners` gives them.
    Q_INVOKABLE QString shaped(const QString &path, const QList<int> &corners) const;
    Q_INVOKABLE QString fileUrl(const QString &path) const { return QUrl::fromLocalFile(path).toString(QUrl::FullyEncoded); }
    Q_INVOKABLE QString fileName(const QString &path) const { return path.section(QLatin1Char('/'), -1); }
    Q_INVOKABLE QString localPath(const QUrl &url) const { return url.toLocalFile(); }
    // Where a file the user keeps goes, unless another place is chosen.
    Q_INVOKABLE QString keepingFolder() const;
    Q_INVOKABLE QString clock(qint64 ms) const;
    // Does what the note `offered` with that number was about once more.
    Q_INVOKABLE void again(int number);

public Q_SLOTS:
    // Tells of something that failed, with a button for another try where there
    // is one.
    void tell(const QString &text, const Again &again);
    // Shows a chat because the daemon or a notification says so. While a call
    // of that chat rings it is only to bring the window up, and the
    // conversation below stays the one it was; an older daemon does the same for
    // one that was answered. The screen of any other call is left for the chat.
    void bringChat(const QString &account, const QString &chat);
    // One of the actions of the program, by its name in the GTK interface.
    // `settings-page` is told which one.
    void act(const QString &name, const QString &parameter = {});

Q_SIGNALS:
    void visibleChanged();
    void chatShownChanged();
    // `brief`: for what the user already knows and only wants confirmed.
    void toast(const QString &text, bool brief = false);
    // One with another try, see `again`. Only the last one can be taken up.
    void offered(const QString &text, int number);
    // `add-account`, `new-chat`, `settings`, `stickers`, `shortcuts` or `about`.
    // `page` is the one of the settings to open them at, and empty for the list
    // of them.
    void wanted(const QString &screen, const QString &page = {});
    // The window should show the conversation.
    void chatWanted();
    void quitWanted();

private:
    // The lists of the daemon that have come and are not shown yet. One that
    // does not come leaves what there was.
    struct Lists {
        std::optional<QJsonArray> accounts, chats, calls;
    };
    void show(const ChatKey &key);
    void reportFocus();
    void refresh();
    void apply();

    Link *link_;
    Accounts *accounts_;
    Settings *settings_;
    ChatList *chats_;
    Conversation *chat_;
    Calls *calls_;
    QQuickWindow *window_ = nullptr;
    ChatKey pending_;
    Lists lists_;
    // How many are still to come, and whether the others wait for them.
    int missing_ = 0;
    bool together_ = true;
    bool chatShown_ = false, sealed_ = false;
    links::Last last_;
    Again again_;
    int offer_ = 0;
};
