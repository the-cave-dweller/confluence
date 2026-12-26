// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Microphone.h"

#include "Cameras.h"
#include "Log.h"

#include <QElapsedTimer>
#include <QFile>
#include <QtEndian>
#include <cmath>
#include <gst/app/gstappsink.h>
#include <gst/gst.h>
#include <optional>

namespace {

// Samples in a second, and in a tenth of one.
constexpr int RATE = 48'000, STRETCH = RATE / 10;
// How often a microphone in use is looked after, and how long the file has to
// get its end.
constexpr int LOOK_MS = 100, END_MS = 3'000;

// Loudness of a stretch of 16-bit samples by the sum of their squares, 0 to 100:
// -50 dB and below reads as silence, 0 dB as full scale.
int loudness(double sum, int count)
{
    const double rms = std::sqrt(sum / count) / 32768.0;
    return rms <= 0 ? 0 : int(std::clamp((20.0 * std::log10(rms) + 50.0) * 2.0, 0.0, 100.0));
}

bool has(const char *element)
{
    GstElementFactory *factory = gst_element_factory_find(element);
    if (factory)
        gst_object_unref(factory);
    return factory != nullptr;
}

// Mono 48 kHz Opus at voice bitrate is what both WhatsApp and the Matrix
// voice-message convention expect.
GstElement *pipelineTo(const QString &path, QString *problem)
{
    const QString source = qEnvironmentVariable("CONFLUENCE_MICROPHONE", QStringLiteral("autoaudiosrc"));
    const QString description = source
        + QStringLiteral(" ! audioconvert ! audioresample ! audio/x-raw,format=S16LE,rate=%1,channels=1 ! tee name=t"
                         " t. ! queue ! opusenc bitrate=24000 audio-type=voice ! oggmux max-delay=100000000 max-page-delay=100000000"
                         " ! filesink name=out buffer-mode=unbuffered"
                         " t. ! queue ! appsink name=meter sync=false")
              .arg(RATE);
    GError *error = nullptr;
    GstElement *made = gst_parse_launch(description.toUtf8().constData(), &error);
    if (made)
        gst_object_ref_sink(made);
    if (error) {
        *problem = QString::fromUtf8(error->message);
        g_error_free(error);
        if (made)
            gst_object_unref(made);
        return nullptr;
    }
    GstElement *file = gst_bin_get_by_name(GST_BIN(made), "out");
    g_object_set(file, "location", QFile::encodeName(path).constData(), nullptr);
    gst_object_unref(file);
    return made;
}

} // namespace

std::shared_ptr<Microphone> Microphone::open(const QString &path)
{
    // The last one to need it may be on another thread.
    const std::shared_ptr<Microphone> microphone(new Microphone, [](Microphone *it) { it->deleteLater(); });
    cameras::aside([microphone, path] { microphone->work(path); });
    return microphone;
}

void Microphone::ask(Wish wish)
{
    const QMutexLocker lock(&mutex_);
    // What is over does not begin again, though its file may still go.
    wish_ = std::max(wish, wish_ >= Ends ? wish_ : Runs);
    news_.wakeAll();
}

bool Microphone::waitForEnd(int ms)
{
    QElapsedTimer since;
    since.start();
    QMutexLocker lock(&mutex_);
    while (!over_ && since.elapsed() < ms)
        news_.wait(&mutex_, ulong(ms - since.elapsed()));
    return over_;
}

qint64 Microphone::elapsed() const
{
    const QMutexLocker lock(&mutex_);
    return samples_ * 1000 / RATE;
}

QList<int> Microphone::levels() const
{
    const QMutexLocker lock(&mutex_);
    return levels_;
}

bool Microphone::lacks() const
{
    const QMutexLocker lock(&mutex_);
    return lacks_;
}

Microphone::Wish Microphone::next(Wish now)
{
    QMutexLocker lock(&mutex_);
    if (wish_ == now)
        news_.wait(&mutex_, LOOK_MS);
    return wish_;
}

void Microphone::work(const QString &path)
{
    QString problem;
    GstElement *pipeline = nullptr;
    if (!cameras::startGStreamer()) {
        problem = QStringLiteral("GStreamer does not start");
    } else if (!has("opusenc") || !has("oggmux")) {
        problem = QStringLiteral("GStreamer has no opusenc or no oggmux");
        const QMutexLocker lock(&mutex_);
        lacks_ = true;
    } else {
        pipeline = pipelineTo(path, &problem);
    }
    if (pipeline) {
        GstElement *meter = gst_bin_get_by_name(GST_BIN(pipeline), "meter");
        GstAppSinkCallbacks callbacks = {};
        callbacks.new_sample = [](GstAppSink *sink, gpointer microphone) {
            static_cast<Microphone *>(microphone)->hear(sink);
            return GST_FLOW_OK;
        };
        gst_app_sink_set_callbacks(GST_APP_SINK(meter), &callbacks, this, nullptr);
        gst_object_unref(meter);
    }

    // It begins with what it is asked for by now.
    std::optional<Wish> now;
    // Since it was told to hear, or heard something after that.
    QElapsedTimer quiet;
    qint64 heard = 0;
    while (pipeline && problem.isEmpty()) {
        const Wish wish = now ? next(*now) : Runs;
        if (wish >= Ends)
            break;
        if (wish != now) {
            now = wish;
            const bool turned = gst_element_set_state(pipeline, wish == Runs ? GST_STATE_PLAYING : GST_STATE_PAUSED) != GST_STATE_CHANGE_FAILURE;
            // Its own words say more than that it did not.
            problem = cameras::trouble(pipeline);
            if (!turned && problem.isEmpty())
                problem = QStringLiteral("it does not start or stop");
            else if (turned && wish == Rests)
                Q_EMIT rested();
            quiet.start();
            continue;
        }
        problem = cameras::trouble(pipeline);
        if (const qint64 all = elapsed(); all != heard) {
            heard = all;
            quiet.start();
        }
        // One that was unplugged may just say nothing any more.
        if (problem.isEmpty() && wish == Runs && quiet.elapsed() > patienceMs)
            problem = heard == 0 ? QStringLiteral("nothing is heard") : QStringLiteral("nothing is heard any more");
    }
    if (!problem.isEmpty())
        qCWarning(LOG).noquote() << "[audio] the microphone stopped:" << problem;
    if (pipeline) {
        if (problem.isEmpty())
            end(pipeline);
        gst_element_set_state(pipeline, GST_STATE_NULL);
        gst_object_unref(pipeline);
    }
    {
        const QMutexLocker lock(&mutex_);
        // It may have made the file anew after that was taken away.
        if (wish_ == Gone)
            QFile::remove(path);
        over_ = true;
        news_.wakeAll();
    }
    Q_EMIT ended();
}

// Has the file get its last page. A pipeline that rests lets the end through once
// it goes on, and hears nothing more.
void Microphone::end(GstElement *pipeline)
{
    {
        const QMutexLocker lock(&mutex_);
        if (wish_ == Gone)
            return;
    }
    gst_element_send_event(pipeline, gst_event_new_eos());
    gst_element_set_state(pipeline, GST_STATE_PLAYING);
    GstBus *bus = gst_element_get_bus(pipeline);
    GstMessage *message = nullptr;
    QElapsedTimer since;
    since.start();
    while (!message && since.elapsed() < END_MS)
        message = gst_bus_timed_pop_filtered(bus, LOOK_MS * GST_MSECOND, GstMessageType(GST_MESSAGE_ERROR | GST_MESSAGE_EOS));
    if (message)
        gst_message_unref(message);
    else
        qCWarning(LOG) << "[audio] a recording did not come to its end";
    gst_object_unref(bus);
}

void Microphone::hear(GstAppSink *sink)
{
    GstSample *sample = gst_app_sink_pull_sample(sink);
    if (!sample)
        return;
    GstBuffer *buffer = gst_sample_get_buffer(sample);
    GstMapInfo map;
    if (buffer && gst_buffer_map(buffer, &map, GST_MAP_READ)) {
        QList<int> levels;
        const qsizetype many = qsizetype(map.size / 2);
        for (qsizetype i = 0; i < many; ++i) {
            const double v = qFromLittleEndian<qint16>(map.data + 2 * i);
            sum_ += v * v;
            if (++count_ == STRETCH) {
                levels.append(loudness(sum_, count_));
                sum_ = 0;
                count_ = 0;
            }
        }
        gst_buffer_unmap(buffer, &map);
        const QMutexLocker lock(&mutex_);
        samples_ += many;
        levels_ += levels;
    }
    gst_sample_unref(sample);
}
