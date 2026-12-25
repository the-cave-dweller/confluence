// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Audio.h"

#include "Calls.h"
#include "Conversation.h"
#include "Elements.h"
#include "Log.h"
#include "Paths.h"
#include "Texts.h"

#include <QDateTime>
#include <QFile>
#include <QFileInfo>
#include <QJsonArray>
#include <QtEndian>
#include <cmath>
#include <csignal>

namespace {

// Samples of a voice message's waveform, as the protocols carry it.
constexpr int WAVEFORM_POINTS = 64;
// Samples in a tenth of a second.
constexpr int STRETCH = 4800;

// Loudness of a stretch of 16-bit samples, 0 to 100: -50 dB and below reads as
// silence, 0 dB as full scale.
int loudness(const char *samples, int count)
{
    double sum = 0;
    for (int i = 0; i < count; ++i) {
        const double v = qFromLittleEndian<qint16>(samples + 2 * i);
        sum += v * v;
    }
    const double rms = std::sqrt(sum / count) / 32768.0;
    return rms <= 0 ? 0 : int(std::clamp((20.0 * std::log10(rms) + 50.0) * 2.0, 0.0, 100.0));
}

// Any number of loudness samples in the waveform's fixed length, keeping the
// peak of each stretch.
QJsonArray waveform(const QList<int> &levels)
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
    tick_.setInterval(100);
    connect(&tick_, &QTimer::timeout, this, [this] {
        if (elapsed() >= limitMs)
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
    for (const TakePtr &take : std::as_const(takes_))
        if (take->state != Take::Kept || take->media.isEmpty() || !conversation_->keepsDrafts())
            drop(*take);
}

bool Recorder::active() const
{
    const TakePtr take = shown();
    return take && take->state == Take::Recording;
}

bool Recorder::held() const
{
    const TakePtr take = shown();
    return take && take->state == Take::Kept;
}

int Recorder::level() const
{
    const TakePtr take = shown();
    return active() && !take->levels.isEmpty() ? take->levels.last() : 0;
}

qint64 Recorder::elapsed() const
{
    const TakePtr take = shown();
    return !take ? 0 : take->state == Take::Recording ? take->clock.elapsed() : take->length;
}

void Recorder::tellState()
{
    if (!active())
        tick_.stop();
    Q_EMIT activeChanged();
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

void Recorder::start()
{
    if (chat_.second.isEmpty() || shown())
        return;
    // Asked again each time until they are there.
    able_ = able_ || (hasElement("opusenc").value_or(true) && hasElement("oggmux").value_or(true));
    if (!able_) {
        qCWarning(LOG) << "[audio] GStreamer has no opusenc or no oggmux";
        Q_EMIT toast(text("Voice messages need the GStreamer Opus plugin (gstreamer1.0-plugins-base)."));
        return;
    }
    const QString folder = paths::outgoingDir(chat_.first);
    const auto take = std::make_shared<Take>();
    take->chat = chat_;
    take->path = QStringLiteral("%1/voice-%2.ogg").arg(folder, QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss-zzz")));
    // Made here, so nobody else can read it from its first sample on.
    if (QFile file(take->path); folder.isEmpty() || !file.open(QIODevice::WriteOnly | QIODevice::NewOnly, QFile::ReadOwner | QFile::WriteOwner)) {
        qCWarning(LOG) << "[audio] cannot make" << take->path;
        Q_EMIT toast(text("Could not record audio"));
        return;
    }

    // Mono 48 kHz Opus at voice bitrate is what both WhatsApp and the Matrix
    // voice-message convention expect.
    const QString source = qEnvironmentVariable("CONFLUENCE_MICROPHONE", QStringLiteral("autoaudiosrc"));
    QStringList line{QStringLiteral("-q"), QStringLiteral("-e")};
    line += QProcess::splitCommand(source
        + QStringLiteral(" ! audioconvert ! audioresample ! audio/x-raw,format=S16LE,rate=48000,channels=1 ! tee name=t"
                         " t. ! queue ! opusenc bitrate=24000 audio-type=voice ! oggmux ! filesink name=out"
                         " t. ! queue leaky=downstream ! fdsink fd=1 sync=false"));
    // As its own argument, so a folder with spaces stays whole.
    line.insert(line.indexOf(QStringLiteral("name=out")) + 1, QStringLiteral("location=\"%1\"").arg(QString(take->path).replace(QLatin1Char('"'), QLatin1String("\\\""))));

    auto *process = take->process = new QProcess(this);
    process->setProcessChannelMode(QProcess::ForwardedErrorChannel);
    connect(process, &QProcess::readyReadStandardOutput, this, [this, take] { measure(*take); });
    connect(process, &QProcess::errorOccurred, this, [this, take](QProcess::ProcessError error) {
        if (error == QProcess::FailedToStart) {
            qCWarning(LOG) << "[audio] cannot run gst-launch-1.0";
            lose(take);
        }
    });
    connect(process, &QProcess::finished, this, [this, take] { ended(take); });
    takes_.insert(chat_, take);
    take->clock.start();
    tick_.start();
    process->start(QStringLiteral("gst-launch-1.0"), line, QIODevice::ReadOnly);
    tellState();
}

void Recorder::measure(Take &take)
{
    if (!take.process)
        return;
    take.samples += take.process->readAllStandardOutput();
    qsizetype at = 0;
    for (; take.samples.size() - at >= STRETCH * 2; at += STRETCH * 2)
        take.levels.append(loudness(take.samples.constData() + at, STRETCH));
    take.samples.remove(0, at);
}

// Stops recording. The file is complete when the process has ended. False when
// it is too short to be a message, and gone.
bool Recorder::end(const TakePtr &of)
{
    Take &take = *of;
    take.length = take.clock.elapsed();
    if (take.length < leastMs) {
        drop(take);
        takes_.remove(take.chat);
        tellState();
        Q_EMIT toast(text("Recording too short"));
        return false;
    }
    // With -e an interrupt ends the stream, so the muxer writes its last page.
    if (take.process->state() == QProcess::Starting)
        take.process->waitForStarted(1000);
    // Gone when it could not be started.
    if (!take.process)
        return true;
    if (const qint64 id = take.process->processId(); id > 0)
        ::kill(pid_t(id), SIGINT);
    QTimer::singleShot(3000, take.process, &QProcess::kill);
    return true;
}

void Recorder::ended(const TakePtr &take)
{
    measure(*take);
    // It ends by itself only when the microphone cannot be used.
    if (take->state == Take::Recording || QFileInfo(take->path).size() == 0) {
        lose(take);
        return;
    }
    std::exchange(take->process, nullptr)->deleteLater();
    take->media = {{"kind", "voice"}, {"path", take->path}, {"mime", "audio/ogg; codecs=opus"}, {"duration_ms", take->length}, {"waveform", waveform(take->levels)}};
    if (take->state == Take::Sent)
        Q_EMIT recorded(take->chat.first, take->chat.second, take->media);
    else
        conversation_->holdRecording(take->chat, take->media);
}

void Recorder::lose(const TakePtr &take)
{
    drop(*take);
    if (takes_.value(take->chat) == take) {
        takes_.remove(take->chat);
        tellState();
    }
    Q_EMIT toast(text("Could not record audio"));
}

void Recorder::keep()
{
    if (!active())
        return;
    const TakePtr take = shown();
    take->state = Take::Kept;
    if (end(take))
        tellState();
}

void Recorder::send()
{
    const TakePtr take = shown();
    if (!take || (std::exchange(take->state, Take::Sent) == Take::Recording && !end(take)))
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
    for (const TakePtr &take : takes)
        if (take->state == Take::Kept && take->process && !take->process->waitForFinished(2000))
            qCWarning(LOG) << "[audio] a recording was not complete in time";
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

void Recorder::drop(Take &take)
{
    if (QProcess *process = std::exchange(take.process, nullptr)) {
        process->disconnect(this);
        if (process->state() != QProcess::NotRunning) {
            process->kill();
            process->waitForFinished(1000);
        }
        process->deleteLater();
    }
    QFile::remove(take.path);
}
