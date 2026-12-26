// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Calls.h"

#include "Accounts.h"
#include "CallState.h"
#include "ChatList.h"
#include "Explain.h"
#include "Link.h"
#include "Log.h"
#include "Networks.h"
#include "Texts.h"
#include "VideoLink.h"

#include <QDateTime>

Calls::Calls(Link *link, Accounts *accounts, ChatList *chats, Settings *settings, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
    , chats_(chats)
    , sight_(settings)
{
    // Counts the call's length, and how long it is about to begin.
    tick_.setInterval(500);
    connect(&tick_, &QTimer::timeout, this, &Calls::changed);
    said_.setSingleShot(true);
    connect(&said_, &QTimer::timeout, this, &Calls::dismiss);
    connect(&sight_, &Sight::changed, this, &Calls::changed);
    connect(&sight_, &Sight::toast, this, [this](const QString &text) { Q_EMIT toast(text, false); });
    // The button and the other side are to say what is so.
    connect(&sight_, &Sight::gone, this, [this] { turnCamera(false); });
    connect(&speaker_, &Speaker::changed, this, &Calls::changed);
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (event["event"].toString() != QLatin1String("call"))
            return;
        reported_.insert(event["call"]["id"].toString());
        update(event["call"].toObject());
    });
    // Nothing on the call screen works without the daemon, and it covers the
    // window. If the call is still there, it comes back with the daemon.
    connect(link, &Link::upChanged, this, [this](bool up) {
        reported_.clear();
        if (!up) {
            waiting_.clear();
            unwanted_.clear();
            takeAway();
        }
    });
}

Calls::~Calls()
{
    sight_.disconnect(this);
    stopVideo();
    sight_.begin();
    // The program is not over before the camera is let go.
    cameras::settled(2'000);
}

QString Calls::phase() const
{
    return call_.isEmpty() ? QString() : step_ == Over ? QStringLiteral("over") : ringing() ? QStringLiteral("ringing") : QStringLiteral("going");
}

QString Calls::status() const
{
    if (call_.isEmpty())
        return {};
    if (step_ == Repeating || step_ == Placing)
        return text("Calling…");
    return calls::stateText(call_, QDateTime::currentMSecsSinceEpoch());
}

ChatKey Calls::called(const ChatKey &chat) const
{
    return chats_ ? chats_->calledNow(chat) : chat;
}

ChatKey Calls::with() const
{
    return called({account(), call_["chat"].toString()});
}

QJsonObject Calls::chat() const
{
    return chats_ ? chats_->find({account(), call_["chat"].toString()}) : QJsonObject();
}

static QString networkOf(const Accounts *accounts, const QString &account, const QJsonObject &chat)
{
    return accounts ? networks::of(accounts->find(account)["protocol"].toString(), chat) : QString();
}

QString Calls::networkIcon() const
{
    const QString network = networkOf(accounts_, account(), chat());
    return network.isEmpty() ? QString() : networks::iconOf(network);
}

QString Calls::networkName() const
{
    const QString network = networkOf(accounts_, account(), chat());
    return network.isEmpty() ? QString() : networks::displayName(network);
}

bool Calls::again() const
{
    if (call_.isEmpty())
        return false;
    if (step_ == Going)
        return calls::mayCallAgain(call_, connecting_.isValid() ? std::optional(connecting_.elapsed()) : std::nullopt);
    return step_ == Over && calls::endOf(call_) == calls::End::Stays;
}

QVariantList Calls::cameras() const
{
    QVariantList out;
    for (const Camera &camera : sight_.cameras())
        out.append(QVariantMap{{"id", camera.id}, {"name", camera.name}});
    return out;
}

bool Calls::staysFor(const QString &account, const QString &chat) const
{
    return shown() && with() == called({account, chat}) && (ringing() || (active() && !link_->has(QStringLiteral("switches"))));
}

void Calls::replace(const QJsonArray &calls)
{
    const auto alive = [&](const QJsonObject &call) {
        const QString id = call["id"].toString();
        return reported_.contains(id) || calls::isAmong(id, calls);
    };
    waiting_.removeIf([&](const QJsonObject &call) { return !alive(call); });
    // One that is not among them ended meanwhile, and nothing else will ever
    // say so.
    if (!isFree() && !alive(call_)) {
        takeAway();
        Q_EMIT toast(text("Call ended"), true);
    }
    for (const QJsonValue &call : calls)
        if (!reported_.contains(call["id"].toString()))
            update(call.toObject());
}

void Calls::update(const QJsonObject &call)
{
    if (!call_.isEmpty() && call["id"] == call_["id"]) {
        hear(call);
        return;
    }
    if (giveUp(call))
        return;
    const bool ended = calls::isEnded(call), free = isFree();
    const auto same = std::find_if(waiting_.begin(), waiting_.end(), [&](const QJsonObject &other) { return other["id"] == call["id"]; });
    if (same == waiting_.end()) {
        if (!ended && !free) {
            qCInfo(LOG) << "[call] another one waits";
            waiting_.append(call);
        }
    } else if (ended || free) {
        // It waits no longer, whatever the screen says now.
        waiting_.erase(same);
    } else {
        *same = call;
    }
    if (!ended && free)
        open(call);
}

void Calls::open(const QJsonObject &call)
{
    Q_EMIT begins();
    stopVideo();
    sight_.begin();
    said_.stop();
    ++turn_;
    call_ = call;
    step_ = Going;
    // One that rings is answered on its screen.
    left_ = left_ && !ringing();
    resting_ = false;
    connecting_.invalidate();
    tick_.start();
    // A daemon that lists the outputs of a call itself knows better.
    if (!link_->has(QStringLiteral("call_detail")))
        speaker_.look();
    hear(call);
}

void Calls::hear(const QJsonObject &call)
{
    if (isFree())
        return;
    const QString before = state();
    // Turning it on once more is another try.
    if (call["camera_on"].toBool() != cameraOn())
        sight_.tryAgain();
    call_ = call;
    if (state() != QLatin1String("connecting"))
        connecting_.invalidate();
    else if (!connecting_.isValid())
        connecting_.start();
    if (calls::isEnded(call)) {
        end();
        return;
    }
    if (state() == QLatin1String("active") && before != state())
        Q_EMIT begins();
    startVideo();
    restCamera();
    aim();
    Q_EMIT changed();
}

void Calls::end()
{
    const bool repeating = step_ == Repeating;
    step_ = Over;
    tick_.stop();
    stopVideo();
    sight_.begin();
    qCInfo(LOG) << "[call] it ended";
    if (repeating) {
        place();
        return;
    }
    const QString why = calls::endText(call_);
    const calls::End end = calls::endOf(call_);
    // Whoever waits is worth more than what is said of this one, and than
    // placing it again.
    if (end == calls::End::Gone || !waiting_.isEmpty() || (end == calls::End::Passes && left_)) {
        dismiss();
        Q_EMIT toast(why, end == calls::End::Gone);
        return;
    }
    if (end == calls::End::Passes)
        said_.start(saidMs);
    left_ = false;
    Q_EMIT changed();
}

void Calls::takeAway()
{
    if (call_.isEmpty())
        return;
    ++turn_;
    tick_.stop();
    said_.stop();
    stopVideo();
    sight_.begin();
    call_ = {};
    step_ = Going;
    left_ = resting_ = false;
    Q_EMIT changed();
}

void Calls::dismiss()
{
    takeAway();
    if (!waiting_.isEmpty())
        open(waiting_.takeFirst());
}

void Calls::place()
{
    step_ = Placing;
    said_.stop();
    Q_EMIT changed();
    const QJsonObject action{{"action", "start"}, {"chat", with().second}, {"video", video()}};
    link_->request({{"method", "call"}, {"account", account()}, {"action", action}}, this, [this, turn = turn_](const QJsonObject &reply, const QString &error) {
        const auto unwanted = std::find_if(unwanted_.begin(), unwanted_.end(), [turn](const Unwanted &one) { return one.turn == turn; });
        if (unwanted != unwanted_.end()) {
            // Nobody waits for it any more.
            if (!error.isEmpty()) {
                qCInfo(LOG) << "[call] it was not placed:" << error;
                unwanted_.erase(unwanted);
            } else if (const QString id = reply["call"].toString(); !id.isEmpty() && std::exchange(unwanted->id, id) != id) {
                endUnwanted(unwanted->account, id);
            }
            return;
        }
        if (error.isEmpty())
            return;
        // Unless the screen is of another call by now.
        if (turn == turn_)
            dismiss();
        Q_EMIT toast(explain(error, "Could not start the call"), false);
    });
}

bool Calls::Unwanted::is(const QJsonObject &call) const
{
    if (!id.isEmpty())
        return call["id"] == id;
    return call["account"] == account && call["chat"] == chat && call["outgoing"].toBool() && call["id"] != before;
}

bool Calls::giveUp(const QJsonObject &call)
{
    const auto one = std::find_if(unwanted_.begin(), unwanted_.end(), [&](const Unwanted &unwanted) { return unwanted.is(call); });
    if (one == unwanted_.end())
        return false;
    if (calls::isEnded(call))
        unwanted_.erase(one);
    else if (const QString id = call["id"].toString(); std::exchange(one->id, id) != id)
        endUnwanted(one->account, id);
    return true;
}

void Calls::endUnwanted(const QString &account, const QString &id)
{
    qCInfo(LOG) << "[call] it was given up while it was placed";
    link_->request({{"method", "call"}, {"account", account}, {"action", QJsonObject{{"action", "hangup"}, {"call", id}}}}, this, [this, id](const QJsonObject &, const QString &error) {
        if (error.isEmpty())
            return;
        // It goes on, and needs its screen to be ended from.
        unwanted_.removeIf([&](const Unwanted &one) { return one.id == id; });
        Q_EMIT toast(explain(error, "Could not end the call"), false);
    });
}

void Calls::act(const QJsonObject &call, QJsonObject action)
{
    action["call"] = call["id"];
    link_->request({{"method", "call"}, {"account", call["account"]}, {"action", action}}, this, [this](const QJsonObject &, const QString &error) {
        if (!error.isEmpty())
            Q_EMIT toast(explain(error, "Could not change the call"), false);
    });
}

void Calls::accept()
{
    if (ringing())
        act(call_, {{"action", "accept"}});
}

void Calls::hangUp()
{
    if (call_.isEmpty())
        return;
    if (step_ == Placing || step_ == Over) {
        if (step_ == Placing)
            unwanted_.append({turn_, account(), call_["chat"].toString(), call_["id"].toString(), {}});
        dismiss();
    } else if (step_ == Repeating) {
        // Hung up already, and now for good.
        step_ = Going;
        Q_EMIT changed();
    } else {
        act(call_, {{"action", ringing() ? "reject" : "hangup"}});
    }
}

void Calls::mute(bool muted)
{
    if (step_ == Going && active() && muted != this->muted())
        act(call_, {{"action", "mute"}, {"muted", muted}});
}

void Calls::turnCamera(bool on)
{
    if (step_ == Going && active() && on != cameraOn())
        act(call_, {{"action", "camera"}, {"enabled", on}});
}

void Calls::callAgain()
{
    if (!again())
        return;
    if (step_ == Over) {
        place();
        return;
    }
    step_ = Repeating;
    Q_EMIT changed();
    act(call_, {{"action", "hangup"}});
}

void Calls::leave()
{
    if (!shown() || ringing())
        return;
    if (step_ == Over) {
        dismiss();
        return;
    }
    left_ = true;
    qCInfo(LOG) << "[call] its screen was left";
    restCamera();
    aim();
    // Nobody needs to know what cameras there are now.
    sight_.watch(false);
    Q_EMIT changed();
}

void Calls::comeBack()
{
    if (!left_)
        return;
    left_ = false;
    if (std::exchange(resting_, false) && step_ == Going)
        act(call_, {{"action", "camera"}, {"enabled", true}});
    startVideo();
    aim();
    Q_EMIT changed();
}

bool Calls::keepsWindow()
{
    if (call_.isEmpty())
        return false;
    if (step_ == Over) {
        takeAway();
        return false;
    }
    comeBack();
    return true;
}

// The pictures go only while the call is up and has a socket to carry them.
void Calls::startVideo()
{
    if (step_ != Going || !video())
        return;
    if (!left_)
        sight_.watch(true);
    const QString socket = call_["video_socket"].toString();
    if (pictures_ || state() != QLatin1String("active") || socket.isEmpty())
        return;
    pictures_ = std::make_unique<VideoLink>(socket);
    connect(pictures_.get(), &VideoLink::localPicture, this, &Calls::localPicture);
    connect(pictures_.get(), &VideoLink::remotePicture, this, [this](const QImage &picture) {
        Q_EMIT remotePicture(picture);
        if (seesRemote_ == picture.isNull()) {
            seesRemote_ = !picture.isNull();
            Q_EMIT changed();
        }
    });
    sight_.setVideo(pictures_.get());
}

void Calls::stopVideo()
{
    sight_.setVideo(nullptr);
    if (!pictures_)
        return;
    pictures_.reset();
    seesRemote_ = false;
    // The next call begins without the last ones of this.
    Q_EMIT remotePicture({});
    Q_EMIT localPicture({});
}

// Nobody is filmed in passing: the camera of a call whose screen was left is
// off, and the other side is told so.
void Calls::restCamera()
{
    if (!left_ || resting_ || step_ != Going || !cameraOn() || state() != QLatin1String("active"))
        return;
    resting_ = true;
    act(call_, {{"action", "camera"}, {"enabled", false}});
}

void Calls::aim()
{
    sight_.want(cameraOn() && !left_ && step_ == Going);
}
