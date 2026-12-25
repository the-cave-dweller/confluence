// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Background.h"

#include "Calls.h"
#include "Log.h"
#include "Player.h"

#include <QCloseEvent>
#include <QGuiApplication>
#include <QWindow>

// How long the program stays for something paused.
static constexpr int PAUSED_MS = 10 * 60 * 1000;

Background::Unseen Background::unseen(const PlayState &state)
{
    return !state.track ? Unseen::Ends : state.playing ? Unseen::Stays : Unseen::Waits;
}

Background::Background(QWindow *window, Player *player, Calls *calls, QObject *parent)
    : QObject(parent)
    , window_(window)
    , player_(player)
    , calls_(calls)
{
    patience_.setSingleShot(true);
    patience_.setInterval(PAUSED_MS);
    connect(&patience_, &QTimer::timeout, this, &Background::over);
    connect(player, &Player::changed, this, &Background::follow);
    connect(window, &QWindow::visibleChanged, this, [this](bool visible) {
        if (visible && std::exchange(away_, false)) {
            patience_.stop();
            QGuiApplication::setQuitOnLastWindowClosed(true);
        }
    });
    window->installEventFilter(this);
}

bool Background::eventFilter(QObject *object, QEvent *event)
{
    if (object != window_ || event->type() != QEvent::Close)
        return false;
    if (calls_->keepsWindow()) {
        event->ignore();
        return true;
    }
    if (unseen(player_->state()) != Unseen::Stays)
        return false;
    qCInfo(LOG) << "[app] the window is closed and playing goes on";
    event->ignore();
    QGuiApplication::setQuitOnLastWindowClosed(false);
    // A finger that is on the window is not seen to let go any more.
    player_->letGo();
    window_->hide();
    away_ = true;
    Q_EMIT hidden();
    return true;
}

void Background::follow()
{
    if (!away_)
        return;
    switch (unseen(player_->state())) {
    case Unseen::Stays:
        patience_.stop();
        break;
    case Unseen::Waits:
        if (!patience_.isActive())
            patience_.start();
        break;
    case Unseen::Ends:
        Q_EMIT over();
        break;
    }
}
