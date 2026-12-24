// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Shell.h"

#include "Accounts.h"
#include "Calls.h"
#include "Conversation.h"
#include "Link.h"
#include "Log.h"
#include "Pictures.h"

#include <QClipboard>
#include <QDesktopServices>
#include <QGuiApplication>

Shell::Shell(Link *link, Accounts *accounts, ChatList *chats, Conversation *chat, Calls *calls, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
    , chats_(chats)
    , chat_(chat)
    , calls_(calls)
{
    connect(link, &Link::upChanged, this, [this](bool up) {
        if (up)
            refresh();
    });
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (event["event"].toString() != QLatin1String("open_chat"))
            return;
        openChat(event["account"].toString(), event["chat"].toString());
        present();
    });
    connect(calls, &Calls::changed, this, [this, was = false]() mutable {
        // A call that rings needs its screen.
        if (!was && calls_->ringing())
            present();
        was = calls_->active();
    });
    // Read as it arrives when the chat is on screen.
    connect(chat, &Conversation::received, this, &Shell::reportFocus);
    connect(chat, &Conversation::opened, this, &Shell::reportFocus);
}

bool Shell::visible() const
{
    return window_ && window_->isVisible() && window_->visibility() != QWindow::Minimized;
}

void Shell::setWindow(QQuickWindow *window)
{
    window_ = window;
    connect(window, &QWindow::activeChanged, this, [this] {
        reportFocus();
        if (window_->isActive())
            chats_->refreshTimes();
    });
    connect(window, &QWindow::visibilityChanged, this, &Shell::visibleChanged);
}

void Shell::setChatShown(bool shown)
{
    if (shown == chatShown_)
        return;
    chatShown_ = shown;
    Q_EMIT chatShownChanged();
    reportFocus();
}

void Shell::present()
{
    if (!window_)
        return;
    if (window_->visibility() == QWindow::Minimized || !window_->isVisible())
        window_->showNormal();
    window_->raise();
    window_->requestActivate();
}

void Shell::refresh()
{
    link_->request({{"method", "list_accounts"}}, this, [this](const QJsonObject &reply, const QString &error) {
        if (error.isEmpty())
            accounts_->replace(reply["accounts"].toArray());
    });
    link_->request({{"method", "list_chats"}, {"account", QJsonValue::Null}}, this, [this](const QJsonObject &reply, const QString &error) {
        if (!error.isEmpty())
            return;
        chats_->replace(reply["chats"].toArray());
        if (const ChatKey pending = std::exchange(pending_, {}); !pending.second.isEmpty())
            openChat(pending.first, pending.second);
        else if (chat_->isOpen())
            // What came while the daemon was away is only in its store.
            chat_->show(chats_->find(chat_->key()));
        reportFocus();
    });
    link_->request({{"method", "list_calls"}}, this, [this](const QJsonObject &reply, const QString &error) {
        if (error.isEmpty())
            calls_->replace(reply["calls"].toArray());
    });
}

// Notifications stay quiet only for the chat that is really on screen.
void Shell::reportFocus()
{
    QJsonValue shown = QJsonValue::Null;
    if (window_ && window_->isActive() && chatShown_ && chat_->isOpen()) {
        shown = QJsonArray{chat_->account(), chat_->chat()};
        if (chats_->find(chat_->key())["unread"].toInt() > 0)
            link_->send({{"method", "mark_read"}, {"account", chat_->account()}, {"chat", chat_->chat()}});
    }
    if (link_->up())
        link_->send({{"method", "focus"}, {"chat", shown}});
}

void Shell::openChat(const QString &account, const QString &chat)
{
    const ChatKey key(account, chat);
    if (!chats_->contains(key)) {
        pending_ = key;
        return;
    }
    if (chat_->key() != key)
        chat_->show(chats_->find(key));
    Q_EMIT chatWanted();
}

void Shell::closeChat()
{
    chat_->close();
}

void Shell::openFile(const QString &path)
{
    if (sealed_)
        qCInfo(LOG) << "[app] would open" << path;
    else if (!QDesktopServices::openUrl(QUrl::fromLocalFile(path)))
        qCWarning(LOG) << "[app] cannot open" << path;
}

void Shell::openAddress(const QString &address)
{
    const QUrl url(address);
    // It comes from a server: only the web is opened.
    if (url.scheme() != QLatin1String("https") && url.scheme() != QLatin1String("http"))
        return;
    if (sealed_)
        qCInfo(LOG) << "[app] would open" << address;
    else
        QDesktopServices::openUrl(url);
}

void Shell::copy(const QString &text)
{
    QGuiApplication::clipboard()->setText(text);
}

QString Shell::picture(const QString &path, int radius) const
{
    return pictures::address(path, radius);
}

QString Shell::clock(qint64 ms) const
{
    return QStringLiteral("%1:%2").arg(ms / 60000).arg(ms / 1000 % 60, 2, 10, QLatin1Char('0'));
}

void Shell::act(const QString &name)
{
    static const QStringList screens{QStringLiteral("add-account"), QStringLiteral("accounts"), QStringLiteral("stickers"), QStringLiteral("appearance"), QStringLiteral("about")};
    if (name == QLatin1String("quit")) {
        Q_EMIT quitWanted();
    } else if (screens.contains(name)) {
        present();
        Q_EMIT wanted(name);
    } else {
        qCWarning(LOG) << "[app] unknown action" << name;
    }
}
