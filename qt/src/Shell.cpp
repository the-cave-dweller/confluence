// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Shell.h"

#include "Accounts.h"
#include "Calls.h"
#include "Conversation.h"
#include "Link.h"
#include "Log.h"
#include "Media.h"
#include "Pages.h"
#include "Pictures.h"
#include "Settings.h"
#include "Texts.h"

#include <QClipboard>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QDBusUnixFileDescriptor>
#include <QDateTime>
#include <QDesktopServices>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QGuiApplication>
#include <QStandardPaths>

Shell::Shell(Link *link, Accounts *accounts, Settings *settings, ChatList *chats, Conversation *chat, Calls *calls, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
    , settings_(settings)
    , chats_(chats)
    , chat_(chat)
    , calls_(calls)
{
    connect(link, &Link::upChanged, this, [this](bool up) {
        if (up)
            refresh();
    });
    // Without the daemon they are not known, and what they said last holds.
    connect(settings, &Settings::changed, chat, [chat, settings] {
        if (settings->known())
            chat->wantPreviews(settings->raw()["privacy"]["link_previews"].toBool());
    });
    connect(link, &Link::overdue, this, [this] {
        qCWarning(LOG) << "[app] the daemon leaves" << missing_ << "of its lists without an answer";
        together_ = false;
        apply();
    });
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (event["event"].toString() != QLatin1String("open_chat"))
            return;
        bringChat(event["account"].toString(), event["chat"].toString());
        present();
    });
    connect(calls, &Calls::changed, this, [this, was = false]() mutable {
        // A call that rings needs its screen, unless calls are not to be told
        // of, or nothing of its account: then it is only in a window that is
        // there already.
        const auto told = [this](const QString &setting) { return pages::value(setting, settings_->raw()).toBool(true); };
        if (!was && calls_->ringing() && told(QStringLiteral("notifications.calls")) && told(QStringLiteral("notifications.accounts.") + calls_->account()))
            present();
        was = calls_->active();
    });
    // Read as it arrives when the chat is on screen.
    connect(chat, &Conversation::received, this, &Shell::reportFocus);
    connect(chat, &Conversation::opened, this, &Shell::reportFocus);
    connect(chat, &Conversation::closed, this, &Shell::reportFocus);
    connect(chat, &Conversation::renamed, this, [this](const ChatKey &, const ChatKey &now) {
        if (chat_->key() != now)
            return;
        chats_->setOpened(now);
        reportFocus();
    });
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
        if (!window_->isActive())
            return;
        chats_->refreshTimes();
        chat_->refreshDays();
    });
    connect(window, &QWindow::visibilityChanged, this, &Shell::visibleChanged);
}

void Shell::setChatShown(bool shown)
{
    if (shown == chatShown_)
        return;
    chatShown_ = shown;
    // What came meanwhile, before the daemon is told that it is read.
    if (shown)
        chat_->comeBack(chats_->find(chat_->key())["unread"].toInt());
    else
        chat_->outOfSight();
    Q_EMIT chatShownChanged();
    reportFocus();
}

void Shell::present()
{
    if (!window_)
        return;
    // As it was left: one that was maximized is so again.
    if (window_->windowStates() & Qt::WindowMinimized)
        window_->setWindowStates(window_->windowStates() & ~Qt::WindowMinimized);
    window_->setVisible(true);
    window_->raise();
    window_->requestActivate();
}

// Asks for everything the daemon has. What it reports until the lists are in
// is newer than they are, so it waits and is applied after them. When the wait
// is overdue, those that came are shown, and each of the others as it comes:
// `replace` then keeps what was reported since.
void Shell::refresh()
{
    link_->hold();
    lists_ = {};
    missing_ = 3;
    together_ = true;
    const auto ask = [this](const QJsonObject &request, const char *name, std::optional<QJsonArray> Lists::*list) {
        link_->request(request, this, [this, name, list](const QJsonObject &reply, const QString &error) {
            if (error.isEmpty())
                lists_.*list = reply[QLatin1String(name)].toArray();
            else
                qCWarning(LOG) << "[app] asking for the" << name << "failed:" << error;
            --missing_;
            if (link_->up() && (missing_ == 0 || !together_))
                apply();
        });
    };
    ask({{"method", "list_accounts"}}, "accounts", &Lists::accounts);
    ask({{"method", "list_chats"}, {"account", QJsonValue::Null}}, "chats", &Lists::chats);
    ask({{"method", "list_calls"}}, "calls", &Lists::calls);
    // What came while the daemon was away is only in its store.
    chat_->reload();
}

void Shell::apply()
{
    const Lists lists = std::exchange(lists_, {});
    // The accounts first: the other two show what they say.
    if (lists.accounts)
        accounts_->replace(*lists.accounts);
    if (lists.chats)
        chats_->replace(*lists.chats);
    if (lists.calls)
        calls_->replace(*lists.calls);
    if (missing_ == 0) {
        // One that was refused is not waited for any longer.
        accounts_->setLoaded();
        chats_->setLoaded();
    }
    link_->release();
    // Only now: the chat may be one that was just reported.
    if (const ChatKey pending = std::exchange(pending_, {}); !pending.second.isEmpty())
        openChat(pending.first, pending.second);
    reportFocus();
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
    // What asks for it may be from before it got another id.
    const ChatKey key = chats_->calledNow({account, chat});
    if (!chats_->contains(key)) {
        pending_ = key;
        return;
    }
    chats_->reveal(key);
    show(key);
}

void Shell::show(const ChatKey &key)
{
    // One that was asked for before it is no longer wanted.
    pending_ = {};
    chats_->setOpened(key);
    const QJsonObject chat = chats_->find(key);
    if (chat_->key() != key)
        chat_->show(chat);
    // The mark made by hand is for the next time it is opened, which is now.
    // Coming back to the window does not take it away.
    if (chat["marked_unread"].toBool() && chat["unread"].toInt() == 0)
        link_->send({{"method", "mark_read"}, {"account", key.first}, {"chat", key.second}});
    Q_EMIT chatWanted();
}

void Shell::bringChat(const QString &account, const QString &chat)
{
    if (calls_->staysFor(account, chat))
        return;
    calls_->leave();
    openChat(account, chat);
}

void Shell::closeChat()
{
    chat_->close();
}

void Shell::tryAgain()
{
    link_->tryAgain();
}

void Shell::openFile(const QString &path)
{
    if (sealed_) {
        qCInfo(LOG) << "[app] would open" << path;
    } else if (!QDesktopServices::openUrl(QUrl::fromLocalFile(path))) {
        qCWarning(LOG) << "[app] no program opened a file";
        Q_EMIT toast(text("Could not open the file"));
    }
}

// The desktop asks which program it is to be. Where it has nothing to ask with,
// the program for such files opens it.
void Shell::openWith(const QString &path)
{
    if (sealed_) {
        qCInfo(LOG) << "[app] would let choose what opens" << path;
        return;
    }
    QFile file(path);
    if (!file.open(QIODevice::ReadOnly)) {
        Q_EMIT toast(text("Could not open the file"));
        return;
    }
    QDBusMessage ask = QDBusMessage::createMethodCall(QStringLiteral("org.freedesktop.portal.Desktop"), QStringLiteral("/org/freedesktop/portal/desktop"),
        QStringLiteral("org.freedesktop.portal.OpenURI"), QStringLiteral("OpenFile"));
    // The descriptor is of the message's own: the file may be closed.
    ask << QString() << QVariant::fromValue(QDBusUnixFileDescriptor(file.handle())) << QVariantMap{{QStringLiteral("ask"), true}};
    auto *answer = new QDBusPendingCallWatcher(QDBusConnection::sessionBus().asyncCall(ask), this);
    connect(answer, &QDBusPendingCallWatcher::finished, this, [this, answer, path] {
        answer->deleteLater();
        if (!answer->isError())
            return;
        qCInfo(LOG) << "[app] nothing to choose a program with:" << answer->error().name();
        openFile(path);
    });
}

QString Shell::keepingFolder() const
{
    const QString downloads = QStandardPaths::writableLocation(QStandardPaths::DownloadLocation);
    return QFileInfo(downloads).isDir() ? downloads : QDir::homePath();
}

void Shell::openAddress(const QString &address)
{
    const QUrl url(address);
    // It comes from a server: only the web is opened, and once by two taps.
    if ((url.scheme() != QLatin1String("https") && url.scheme() != QLatin1String("http")) || !last_.opens(address, QDateTime::currentMSecsSinceEpoch()))
        return;
    if (sealed_) {
        qCInfo(LOG) << "[app] would open" << address;
    } else if (!QDesktopServices::openUrl(url)) {
        qCWarning(LOG) << "[app] no program opens a link";
        Q_EMIT toast(text("Could not open the link"));
    }
}

QString Shell::linked(const QString &text)
{
    return links::markup(text);
}

void Shell::letThrough(QQuickItem *item)
{
    item->setAcceptedMouseButtons(Qt::NoButton);
}

void Shell::copy(const QString &text)
{
    QGuiApplication::clipboard()->setText(text);
}

QString Shell::picture(const QString &path, int radius) const
{
    return pictures::address(path, radius);
}

QString Shell::cover(const QString &path, int radius) const
{
    return pictures::coverAddress(path, {radius, radius, radius, radius});
}

QString Shell::shaped(const QString &path, const QList<int> &corners) const
{
    return pictures::coverAddress(path, corners);
}

QString Shell::clock(qint64 ms) const
{
    return media::clock(ms);
}

void Shell::tell(const QString &text, const Again &again)
{
    if (!again) {
        Q_EMIT toast(text);
        return;
    }
    again_ = again;
    Q_EMIT offered(text, ++offer_);
}

void Shell::again(int number)
{
    // An older one is of something that is over.
    if (const Again again = number == offer_ ? std::exchange(again_, {}) : Again())
        again();
}

void Shell::act(const QString &name, const QString &parameter)
{
    static const QStringList screens{
        QStringLiteral("add-account"), QStringLiteral("new-chat"), QStringLiteral("settings"), QStringLiteral("stickers"), QStringLiteral("shortcuts"),
        QStringLiteral("about")};
    // Two pages of the settings had a screen of their own once.
    static const QStringList pagesOnce{QStringLiteral("accounts"), QStringLiteral("appearance")};
    if (name == QLatin1String("quit")) {
        Q_EMIT quitWanted();
    } else if (screens.contains(name)) {
        present();
        Q_EMIT wanted(name);
    } else if (name == QLatin1String("settings-page") || pagesOnce.contains(name)) {
        const QString page = pagesOnce.contains(name) ? name : parameter;
        present();
        Q_EMIT wanted(QStringLiteral("settings"), pages::ids().contains(page) ? page : QString());
    } else {
        qCWarning(LOG) << "[app] unknown action" << name;
    }
}
