// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Sight.h"

#include "Settings.h"
#include "Texts.h"
#include "VideoLink.h"

Sight::Sight(Settings *settings, QObject *parent)
    : QObject(parent)
    , settings_(settings)
{
    lost_.setSingleShot(true);
    connect(&lost_, &QTimer::timeout, this, &Sight::look);
    if (settings_) {
        connect(settings_, &Settings::changed, this, [this] {
            // The daemon has them by now.
            turned_.removeIf([this](auto turned) { return settings_->value(QStringLiteral("calls.rotation.") + turned.key()).toInt() == turned.value(); });
            aim();
        });
    }
}

Sight::~Sight() = default;

void Sight::begin()
{
    watch(false);
    setVideo(nullptr);
    wanted_ = false;
    lost_.stop();
    chosen_.clear();
    tryAgain();
}

void Sight::watch(bool on)
{
    if (on == bool(watch_))
        return;
    watch_ = on ? std::make_unique<cameras::Watch>() : nullptr;
    if (on) {
        connect(watch_.get(), &cameras::Watch::changed, this, [this] {
            // One came or went, or they are known by now.
            tryAgain();
            aim();
            Q_EMIT changed();
        });
    }
    Q_EMIT changed();
}

void Sight::setVideo(VideoLink *video)
{
    if (video == video_)
        return;
    video_ = video;
    open_.reset();
    change_.reset();
    if (!video_)
        return;
    connect(video_, &VideoLink::opened, this, &Sight::hearOpened);
    connect(video_, &VideoLink::failed, this, &Sight::hearFailed);
    connect(video_, &VideoLink::lost, this, &Sight::hearLost);
    aim();
}

void Sight::want(bool on)
{
    if (on == wanted_)
        return;
    wanted_ = on;
    aim();
}

void Sight::tryAgain()
{
    failed_.reset();
    none_ = false;
}

const QList<Camera> &Sight::cameras() const
{
    static const QList<Camera> none;
    return watch_ ? watch_->cameras() : none;
}

QString Sight::camera() const
{
    return change_ ? change_->shot.camera.id : open_ ? open_->camera.id : QString();
}

QString Sight::setting(const char *name) const
{
    return settings_ ? settings_->value(QStringLiteral("calls.") + QLatin1String(name)).toString() : QString();
}

int Sight::turns(const QString &id) const
{
    if (const auto turned = turned_.constFind(id); turned != turned_.cend())
        return *turned;
    return settings_ ? settings_->value(QStringLiteral("calls.rotation.") + id).toInt() & 3 : 0;
}

void Sight::remember(const QJsonObject &values)
{
    if (settings_)
        settings_->remember(QStringLiteral("calls"), values);
}

void Sight::aim()
{
    if (!video_)
        return;
    if (!wanted_) {
        if (open_ || change_) {
            video_->close();
            open_.reset();
            change_.reset();
            Q_EMIT changed();
        }
        return;
    }
    if (!watch_ || !watch_->ready())
        return;
    const Camera *camera = cameras::find(cameras(), chosen_);
    if (!camera)
        camera = cameras::starting(cameras(), setting("camera"), setting("last_camera"));
    if (!camera) {
        if (!std::exchange(none_, true))
            Q_EMIT toast(text("No camera found"));
        return;
    }
    const Shot shot{*camera, turns(camera->id)};
    if (shot == (change_ ? std::optional(change_->shot) : open_) || shot == failed_)
        return;
    change_ = {video_->open(shot, open_), shot};
    Q_EMIT changed();
}

void Sight::hearOpened(quint64 number)
{
    if (!change_ || change_->number != number)
        return;
    open_ = std::exchange(change_, {})->shot;
    const Camera camera = open_->camera;
    chosen_ = camera.id;
    const QString last = setting("last_camera");
    if (camera.facing == Camera::Back)
        back_ = camera.id;
    else if (back_.isEmpty())
        // From an earlier run, as far as the settings know.
        back_ = last;
    if (camera.id != last)
        remember(cameras::used(camera.id));
    aim();
    Q_EMIT changed();
}

void Sight::hearFailed(quint64 number, bool back)
{
    if (!change_ || change_->number != number)
        return;
    failed_ = std::exchange(change_, {})->shot;
    if (!back)
        open_.reset();
    else if (open_)
        chosen_ = open_->camera.id;
    Q_EMIT toast(text("Could not start that camera"));
    aim();
    Q_EMIT changed();
}

void Sight::hearLost()
{
    if (change_ || !open_)
        return;
    failed_ = std::exchange(open_, {});
    lost_.start(replacedMs);
    aim();
    Q_EMIT changed();
}

void Sight::look()
{
    if (!video_ || !wanted_ || open_ || change_)
        return;
    // That there is none was said already.
    if (!none_)
        Q_EMIT toast(text("Could not start that camera"));
    Q_EMIT gone();
}

void Sight::flip()
{
    QString from = camera();
    // One that does not start is not the way out of itself.
    if (from.isEmpty())
        from = failed_ ? failed_->camera.id : chosen_;
    if (const Camera *next = cameras::other(cameras(), from, back_.isEmpty() ? setting("last_camera") : back_))
        choose(next->id);
}

void Sight::choose(const QString &id)
{
    chosen_ = id;
    failed_.reset();
    aim();
    Q_EMIT changed();
}

void Sight::rotate()
{
    const QString id = camera();
    if (id.isEmpty())
        return;
    const int turns = (this->turns(id) + 1) % 4;
    turned_.insert(id, turns);
    failed_.reset();
    remember(cameras::turned(id, turns));
    aim();
    Q_EMIT changed();
}
