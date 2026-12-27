// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Audio.h"

#include "Calls.h"
#include "Conversation.h"
#include "Log.h"
#include "Microphone.h"
#include "Paths.h"
#include "Texts.h"

#include <QDateTime>
#include <QFile>
#include <QFileInfo>
#include <QJsonArray>

namespace {

// Samples of a voice message's waveform, as the protocols carry it.
constexpr int WAVEFORM_POINTS = 64;

// Any number of loudness samples in the waveform's fixed length, keeping the
// peak of each stretch.
QJsonArray waveformOf(const QList<int> &levels)
{
    QJsonArray out;
    const qsizetype n = levels.size();
    for (qsizetype i = 0; n > 0 && i < WAVEFORM_POINTS; ++i) {
        const qsizetype from = i * n / WAVEFORM_POINTS;
        const qsizetype to = std::clamp<qsizetype>(((i + 1) * n + WAVEFORM_POINTS - 1) / WAVEFORM_POINTS, from + 1, n);
        out.append(*std::max_element(levels.begin() + from, levels.begin() + to));
    }
    return out;
}

} // namespace

Recorder::Recorder(ChatList *chats, Conversation *chat, Calls *calls, QObject *parent)
    : QObject(parent)
    , conversation_(chat)
{
    now_.start();
    tick_.setInterval(STEP_MS);
    connect(&tick_, &QTimer::timeout, this, [this] {
        // By the clock: a microphone may hear less than that.
        if (const TakePtr take = shown(); take && take->open() >= limitMs)
            keep();
        else
            Q_EMIT ticked();
    });
    connect(this, &Recorder::recorded, chat, &Conversation::sendRecording);
    connect(chat, &Conversation::recordingRefused, this, &Recorder::giveBack);
    connect(chat, &Conversation::recordingKept, this, &Recorder::giveBack);
    connect(chat, &Conversation::draftDropped, this, &Recorder::forget);
    connect(chat, &Conversation::opened, this, [this, chat] { setChat(chat->key()); });
    connect(chat, &Conversation::closed, this, [this] { setChat({}); });
    connect(chats, &ChatList::gone, this, &Recorder::forget);
    connect(chats, &ChatList::renamed, this, &Recorder::follow);
    // A call takes the microphone and covers the composer.
    connect(calls, &Calls::begins, this, &Recorder::keep);
}

Recorder::~Recorder()
{
    // Nothing would offer them again, unless they are kept.
    QList<std::shared_ptr<Microphone>> open;
    for (const TakePtr &take : std::as_const(takes_))
        if (take->state != Take::Kept || take->media.isEmpty() || !conversation_->keepsDrafts())
            open.append(drop(*take));
    // They take away what they made meanwhile.
    for (const auto &microphone : std::as_const(open))
        if (microphone)
            microphone->waitForEnd(1000);
}

QString Recorder::look() const
{
    const TakePtr take = shown();
    if (!take)
        return {};
    return take->state == Take::Kept ? QStringLiteral("kept") : take->state == Take::Paused ? QStringLiteral("paused")
        : hold_.isHeld() ? QStringLiteral("held") : QStringLiteral("runs");
}

bool Recorder::active() const
{
    const TakePtr take = shown();
    return take && take->state == Take::Recording;
}

bool Recorder::paused() const
{
    const TakePtr take = shown();
    return take && take->state == Take::Paused;
}

bool Recorder::kept() const
{
    const TakePtr take = shown();
    return take && take->state == Take::Kept;
}

bool Recorder::lasts() const
{
    return hold_.lasts(now_.elapsed());
}

qint64 Recorder::elapsed() const
{
    const TakePtr take = shown();
    return !take ? 0 : take->lasts() ? take->microphone->elapsed() : take->length;
}

QVariantList Recorder::levels() const
{
    QVariantList out;
    if (active()) {
        const QList<int> all = shown()->microphone->levels();
        for (const int level : all.last(std::min<qsizetype>(all.size(), LEVELS)))
            out.append(level);
    }
    return out;
}

int Recorder::counted() const
{
    return active() ? int(shown()->microphone->levels().size()) : 0;
}

QVariantList Recorder::waveform() const
{
    const TakePtr take = shown();
    if (!take || take->state == Take::Recording)
        return {};
    return (take->microphone ? waveformOf(take->microphone->levels()) : take->media["waveform"].toArray()).toVariantList();
}

std::optional<Track> Recorder::soFar() const
{
    if (!paused() && !kept())
        return {};
    return Track::take(shown()->path, elapsed());
}

void Recorder::tellState()
{
    if (!active())
        tick_.stop();
    else if (!tick_.isActive())
        tick_.start();
    Q_EMIT changed();
    Q_EMIT ticked();
}

void Recorder::setChat(const ChatKey &chat)
{
    if (chat == chat_)
        return;
    keep();
    chat_ = chat;
    tellState();
}

void Recorder::forget(const ChatKey &chat)
{
    if (const TakePtr take = takes_.take(chat)) {
        if (chat == chat_) {
            hold_.forget();
            Q_EMIT hushed();
        }
        drop(*take);
        tellState();
    }
    conversation_->holdRecording(chat, {});
}

// What is recorded in a conversation, or waits there, stays in it under its
// other id.
void Recorder::follow(const ChatKey &old, const ChatKey &now)
{
    const bool here = chat_ == old;
    if (here)
        chat_ = now;
    if (const TakePtr take = takes_.take(old)) {
        take->chat = now;
        // There is only one for each: of two, the one that is in sight.
        if (const TakePtr other = takes_.value(now); other && !here)
            drop(*take);
        else if (takes_.insert(now, take); other)
            drop(*other);
    }
    conversation_->holdRecording(old, {});
    const TakePtr left = takes_.value(now);
    conversation_->holdRecording(now, left && left->state == Take::Kept ? left->media : QJsonObject());
    tellState();
}

void Recorder::slide(qreal hint)
{
    hint_ = hint;
    Q_EMIT slid();
}

void Recorder::press()
{
    slide(1);
    hold_.press(now_.elapsed(), *this);
}

void Recorder::moves(qreal x, qreal y)
{
    if (!hold_.isHeld())
        return;
    slide(hold::hint(x));
    hold_.moves(x, y, *this);
}

void Recorder::release()
{
    hold_.release(now_.elapsed(), *this);
}

void Recorder::lose()
{
    hold_.lose(*this);
}

void Recorder::cancel()
{
    discard();
    Q_EMIT toast(text("Recording cancelled"));
}

void Recorder::lock()
{
    tellState();
}

bool Recorder::start()
{
    if (chat_.second.isEmpty() || shown())
        return false;
    const QString folder = paths::outgoingDir(chat_.first);
    const auto take = std::make_shared<Take>();
    take->chat = chat_;
    take->path = QStringLiteral("%1/voice-%2.ogg").arg(folder, QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss-zzz")));
    // Made here, so nobody else can read it from its first sample on.
    if (QFile file(take->path); folder.isEmpty() || !file.open(QIODevice::WriteOnly | QIODevice::NewOnly, QFile::ReadOwner | QFile::WriteOwner)) {
        qCWarning(LOG) << "[audio] cannot make" << take->path;
        Q_EMIT toast(text("Could not record audio"));
        return false;
    }
    takes_.insert(chat_, take);
    take->clock.start();
    take->microphone = Microphone::open(take->path);
    connect(take->microphone.get(), &Microphone::rested, this, &Recorder::ticked);
    connect(take->microphone.get(), &Microphone::ended, this, [this, take] { ended(take); });
    tellState();
    return true;
}

void Recorder::pause()
{
    if (!active())
        return;
    hold_.forget();
    const TakePtr take = shown();
    take->state = Take::Paused;
    take->before = take->open();
    take->clock.invalidate();
    take->microphone->rest();
    tellState();
}

void Recorder::resume()
{
    if (!paused())
        return;
    Q_EMIT hushed();
    const TakePtr take = shown();
    take->state = Take::Recording;
    take->clock.start();
    take->microphone->goOn();
    tellState();
}

// Stops recording. The file is complete when the microphone says that it ended.
// False when it is too short to be a message, and gone.
bool Recorder::end(const TakePtr &take)
{
    take->length = take->microphone->elapsed();
    if (take->length < leastMs) {
        // Unless there was enough time for more.
        const bool deaf = take->length == 0 && take->open() >= leastMs;
        lose(take, deaf ? text("Could not record audio") : text("Recording too short"));
        return false;
    }
    take->microphone->finish();
    return true;
}

void Recorder::ended(const TakePtr &take)
{
    // It was dropped, or waited for, meanwhile.
    if (!take->microphone)
        return;
    const bool lacks = take->microphone->lacks();
    take->length = take->microphone->elapsed();
    const bool failed = take->lasts();
    // It ends by itself only when the microphone cannot be used, or not any
    // more. What it heard until then is not lost.
    if (lacks || take->length < std::max(leastMs, 1) || QFileInfo(take->path).size() == 0) {
        lose(take, lacks ? text("Voice messages need the GStreamer Opus plugin (gstreamer1.0-plugins-base).") : text("Could not record audio"));
        return;
    }
    take->media = {{"kind", "voice"}, {"path", take->path}, {"mime", "audio/ogg; codecs=opus"}, {"duration_ms", take->length}, {"waveform", waveformOf(take->microphone->levels())}};
    take->microphone.reset();
    if (take->state == Take::Sent) {
        Q_EMIT recorded(take->chat.first, take->chat.second, take->media);
        return;
    }
    take->state = Take::Kept;
    conversation_->holdRecording(take->chat, take->media);
    if (failed) {
        hold_.forget();
        Q_EMIT toast(text("Could not record audio"));
    }
    if (takes_.value(chat_) == take)
        tellState();
}

// Nothing comes of it, and the user is told why.
void Recorder::lose(const TakePtr &take, const QString &why)
{
    drop(*take);
    if (takes_.value(take->chat) == take) {
        takes_.remove(take->chat);
        if (take->chat == chat_)
            hold_.forget();
        tellState();
    }
    Q_EMIT toast(why);
}

void Recorder::keep()
{
    Q_EMIT hushed();
    hold_.forget();
    const TakePtr take = shown();
    if (!take || !take->lasts())
        return;
    take->state = Take::Kept;
    if (end(take))
        tellState();
}

void Recorder::send()
{
    const TakePtr take = shown();
    if (!take)
        return;
    Q_EMIT hushed();
    hold_.forget();
    const bool lasted = take->lasts();
    take->state = Take::Sent;
    if (lasted && !end(take))
        return;
    takes_.remove(chat_);
    conversation_->holdRecording(chat_, {});
    tellState();
    // One that was kept may still be on its way to its last page.
    if (!take->media.isEmpty())
        Q_EMIT recorded(take->chat.first, take->chat.second, take->media);
}

void Recorder::finish()
{
    keep();
    const QList<TakePtr> takes = takes_.values();
    for (const TakePtr &take : takes) {
        if (take->state != Take::Kept || !take->microphone)
            continue;
        if (take->microphone->waitForEnd(2000))
            ended(take);
        else
            qCWarning(LOG) << "[audio] a recording was not complete in time";
    }
}

void Recorder::discard()
{
    forget(chat_);
}

void Recorder::giveBack(const QString &account, const QString &chat, const QJsonObject &media)
{
    const ChatKey key(account, chat);
    const auto take = std::make_shared<Take>();
    take->chat = key;
    take->path = media["path"].toString();
    take->length = media["duration_ms"].toInteger();
    take->state = Take::Kept;
    take->media = media;
    if (takes_.contains(key)) {
        drop(*take);
        return;
    }
    takes_.insert(key, take);
    conversation_->holdRecording(key, media);
    tellState();
}

std::shared_ptr<Microphone> Recorder::drop(Take &take)
{
    const auto microphone = std::exchange(take.microphone, nullptr);
    if (microphone)
        microphone->drop();
    QFile::remove(take.path);
    return microphone;
}
