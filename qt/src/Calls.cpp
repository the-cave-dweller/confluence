// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Calls.h"

#include "Link.h"
#include "Texts.h"
#include "VideoLink.h"

#include <QDateTime>

Calls::Calls(Link *link, QObject *parent)
    : QObject(parent)
    , link_(link)
{
    // Counts the call's length.
    tick_.setInterval(500);
    connect(&tick_, &QTimer::timeout, this, &Calls::changed);
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (event["event"].toString() == QLatin1String("call"))
            update(event["call"].toObject());
    });
}

Calls::~Calls() = default;

QString Calls::status() const
{
    const QString now = state();
    if (now == QLatin1String("ringing"))
        return video() ? text("Incoming video call") : text("Incoming call");
    if (now == QLatin1String("dialing"))
        return text("Calling…");
    if (now == QLatin1String("connecting"))
        return text("Connecting…");
    const qint64 started = call_["started_ts"].toInteger();
    if (now != QLatin1String("active") || started <= 0)
        return {};
    const qint64 seconds = std::max<qint64>(0, QDateTime::currentMSecsSinceEpoch() - started) / 1000;
    return QStringLiteral("%1:%2").arg(seconds / 60).arg(seconds % 60, 2, 10, QLatin1Char('0'));
}

void Calls::replace(const QJsonArray &calls)
{
    // A call that ended while the daemon was out of reach is over.
    bool alive = false;
    for (const QJsonValue &call : calls)
        alive |= call["id"] == call_["id"];
    if (active() && !alive)
        end();
    for (const QJsonValue &call : calls)
        update(call.toObject());
}

void Calls::update(const QJsonObject &call)
{
    const QString now = call["state"]["state"].toString();
    const bool same = active() && call["id"] == call_["id"];
    if (now == QLatin1String("ended")) {
        if (same) {
            end();
            Q_EMIT toast(text("Call ended"));
        }
        return;
    }
    if (active() && !same) {
        // One call at a time: a second one is declined, as a busy phone does.
        if (now == QLatin1String("ringing"))
            act(call, {{"action", "reject"}});
        return;
    }
    call_ = call;

    // Video runs only while the call is up and has a socket to carry it.
    const QString socket = call["video_socket"].toString();
    if (pictures_) {
        pictures_->setCamera(cameraOn());
    } else if (video() && now == QLatin1String("active") && !socket.isEmpty()) {
        pictures_ = std::make_unique<VideoLink>(socket, cameraOn(), nullptr);
        connect(pictures_.get(), &VideoLink::localPicture, this, &Calls::localPicture);
        connect(pictures_.get(), &VideoLink::remotePicture, this, [this](const QImage &picture) {
            Q_EMIT remotePicture(picture);
            if (seesRemote_ == picture.isNull()) {
                seesRemote_ = !picture.isNull();
                Q_EMIT changed();
            }
        });
    }
    if (now == QLatin1String("active"))
        tick_.start();
    Q_EMIT changed();
}

void Calls::end()
{
    call_ = {};
    tick_.stop();
    pictures_.reset();
    seesRemote_ = false;
    Q_EMIT changed();
}

void Calls::act(const QJsonObject &call, QJsonObject action)
{
    action["call"] = call["id"];
    link_->request({{"method", "call"}, {"account", call["account"]}, {"action", action}}, this, [this](const QJsonObject &, const QString &error) {
        if (!error.isEmpty())
            Q_EMIT toast(daemonText(error));
    });
}

void Calls::accept()
{
    if (active())
        act(call_, {{"action", "accept"}});
}

void Calls::hangUp()
{
    if (active())
        act(call_, {{"action", ringing() ? "reject" : "hangup"}});
}

void Calls::mute(bool muted)
{
    if (active() && muted != this->muted())
        act(call_, {{"action", "mute"}, {"muted", muted}});
}

void Calls::camera(bool on)
{
    if (active() && on != cameraOn())
        act(call_, {{"action", "camera"}, {"enabled", on}});
}
