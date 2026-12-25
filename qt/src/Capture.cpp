// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Capture.h"

#include "Log.h"

#include <QTransform>
#include <gst/app/gstappsink.h>
#include <gst/gst.h>
#include <gst/video/video.h>

namespace {

// How often a camera that is waited for, or in use, is looked after.
constexpr int LOOK_MS = 50, LOOK_AFTER_MS = 500;
constexpr QSize PREVIEW(320, 240);

// The first H.264 encoder this system has, with low-latency settings.
// WhatsApp takes Constrained Baseline with the parameter sets repeated.
QString encoder()
{
    const std::pair<const char *, const char *> known[] = {
        {"x264enc", "x264enc tune=zerolatency speed-preset=ultrafast bitrate=500 key-int-max=30 bframes=0 ! video/x-h264,profile=constrained-baseline"},
        {"openh264enc", "openh264enc bitrate=500000 gop-size=30 complexity=low rate-control=bitrate"},
        {"v4l2h264enc", "v4l2h264enc"},
        {"vah264enc", "vah264enc bitrate=500 key-int-max=30"},
    };
    for (const auto &[name, description] : known) {
        if (GstElementFactory *factory = gst_element_factory_find(name)) {
            gst_object_unref(factory);
            return QString::fromLatin1(description);
        }
    }
    return {};
}

// What a pipeline reported to have gone wrong, if anything.
QString trouble(GstElement *pipeline)
{
    GstBus *bus = gst_element_get_bus(pipeline);
    GstMessage *message = gst_bus_pop_filtered(bus, GstMessageType(GST_MESSAGE_ERROR | GST_MESSAGE_EOS));
    gst_object_unref(bus);
    if (!message)
        return {};
    QString out = QStringLiteral("it gives no more pictures");
    if (GST_MESSAGE_TYPE(message) == GST_MESSAGE_ERROR) {
        GError *error = nullptr;
        gchar *detail = nullptr;
        gst_message_parse_error(message, &error, &detail);
        out = QStringLiteral("%1 (%2)").arg(QString::fromUtf8(error->message), QString::fromUtf8(detail));
        g_error_free(error);
        g_free(detail);
    }
    gst_message_unref(message);
    return out;
}

} // namespace

std::shared_ptr<Capture> Capture::make()
{
    // The last one to need it may be on another thread.
    const std::shared_ptr<Capture> capture(new Capture, [](Capture *it) { it->deleteLater(); });
    cameras::aside([capture] { capture->work(); });
    return capture;
}

void Capture::finish()
{
    const QMutexLocker lock(&mutex_);
    over_ = true;
    news_.wakeAll();
}

void Capture::give(const Job &job)
{
    const QMutexLocker lock(&mutex_);
    job_ = job;
    news_.wakeAll();
}

quint64 Capture::open(const Shot &shot, const std::optional<Shot> &before)
{
    give({shot, before, ++numbers_});
    return numbers_;
}

void Capture::close()
{
    give({});
}

void Capture::askForKey()
{
    GstElement *sink = nullptr;
    {
        const QMutexLocker lock(&mutex_);
        if (running_)
            sink = gst_bin_get_by_name(GST_BIN(running_), "encoded");
    }
    if (!sink)
        return;
    gst_element_send_event(sink, gst_video_event_new_upstream_force_key_unit(GST_CLOCK_TIME_NONE, TRUE, 0));
    gst_object_unref(sink);
}

void Capture::work()
{
    for (;;) {
        QString problem;
        const std::optional<Job> job = next(&problem);
        if (!job && problem.isEmpty())
            break;
        stop();
        if (!job) {
            qCWarning(LOG).noquote() << "[video] the camera stopped:" << problem;
            pause();
            Q_EMIT lost();
            continue;
        }
        if (!job->shot) {
            pause();
            continue;
        }
        Opening opening = start(*job->shot);
        bool back = false;
        if (opening == Failed && job->before) {
            opening = start(*job->before);
            back = opening == Done;
            if (back)
                opening = Failed;
        }
        if (opening == Done) {
            Q_EMIT opened(job->number);
        } else if (opening == Failed) {
            if (!back)
                pause();
            Q_EMIT failed(job->number, back);
        }
    }
    stop();
}

std::optional<Capture::Job> Capture::next(QString *problem)
{
    QMutexLocker lock(&mutex_);
    while (!over_ && !job_) {
        if (!running_) {
            news_.wait(&mutex_);
        } else if (!news_.wait(&mutex_, LOOK_AFTER_MS)) {
            lock.unlock();
            *problem = trouble(running_);
            lock.relock();
            // What there is to do now takes care of it as well.
            if (over_ || job_)
                problem->clear();
            else if (!problem->isEmpty())
                return {};
        }
    }
    return over_ ? std::nullopt : std::exchange(job_, {});
}

Capture::Opening Capture::start(const Shot &shot)
{
    qCInfo(LOG).noquote().nospace() << "[video] camera on: " << cameras::described(shot.camera) << ", " << shot.turns << " quarter turns";
    QString problem;
    GstElement *made = cameras::startGStreamer() ? pipeline(shot, &problem) : nullptr;
    const auto fail = [&] {
        qCWarning(LOG).noquote().nospace() << "[video] camera " << cameras::described(shot.camera) << ": " << problem;
        stop();
        return Failed;
    };
    if (!made)
        return fail();
    begun_.reset();
    mirrored_ = shot.camera.facing == Camera::Front;
    sending_ = true;
    {
        const QMutexLocker lock(&mutex_);
        running_ = made;
        came_ = false;
    }
    const bool started = gst_element_set_state(made, GST_STATE_PLAYING) != GST_STATE_CHANGE_FAILURE;
    // Its own words say more than that it did not start.
    problem = trouble(made);
    if (!started && problem.isEmpty())
        problem = QStringLiteral("it does not start");
    if (!problem.isEmpty())
        return fail();
    askForKey();
    QElapsedTimer since;
    since.start();
    QMutexLocker lock(&mutex_);
    while (!came_) {
        news_.wait(&mutex_, LOOK_MS);
        const bool overtaken = over_ || job_;
        lock.unlock();
        if (overtaken) {
            stop();
            return Overtaken;
        }
        problem = trouble(made);
        if (problem.isEmpty() && since.elapsed() > patienceMs)
            problem = QStringLiteral("no picture came");
        if (!problem.isEmpty())
            return fail();
        lock.relock();
    }
    qCInfo(LOG).noquote() << "[video] its pictures come after" << since.elapsed() << "ms";
    return Done;
}

void Capture::stop()
{
    GstElement *stopped = nullptr;
    {
        const QMutexLocker lock(&mutex_);
        stopped = std::exchange(running_, nullptr);
    }
    if (!stopped)
        return;
    gst_element_set_state(stopped, GST_STATE_NULL);
    gst_object_unref(stopped);
    qCInfo(LOG) << "[video] camera off";
}

void Capture::pause()
{
    if (std::exchange(sending_, false))
        Q_EMIT paused();
}

GstElement *Capture::pipeline(const Shot &shot, QString *problem)
{
    const QString codec = encoder();
    if (codec.isEmpty()) {
        *problem = QStringLiteral("GStreamer has no H.264 encoder installed");
        return nullptr;
    }
    static const char *const TURNS[] = {"", " ! videoflip method=clockwise", " ! videoflip method=rotate-180", " ! videoflip method=counterclockwise"};
    // Turned once they are small, which costs less.
    const QSize own = shot.turns % 2 ? PREVIEW.transposed() : PREVIEW;
    const QString description = QStringLiteral("videoconvert name=in ! videoscale ! videorate ! video/x-raw,width=640,height=480,framerate=15/1%1 ! tee name=t"
                                               " t. ! queue leaky=downstream max-size-buffers=2 ! videoconvert ! videoscale"
                                               " ! video/x-raw,format=BGRx,width=%2,height=%3 ! appsink name=seen max-buffers=1 drop=true sync=false"
                                               " t. ! queue leaky=downstream max-size-buffers=4 ! videoconvert ! video/x-raw,format=I420 ! %4"
                                               " ! h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au"
                                               " ! appsink name=encoded max-buffers=30 sync=false")
                                    .arg(QLatin1String(TURNS[shot.turns & 3]))
                                    .arg(own.width())
                                    .arg(own.height())
                                    .arg(codec);
    GError *error = nullptr;
    GstElement *made = gst_parse_launch(description.toUtf8().constData(), &error);
    if (error) {
        *problem = QString::fromUtf8(error->message);
        g_error_free(error);
        if (made)
            gst_object_unref(gst_object_ref_sink(made));
        return nullptr;
    }
    gst_object_ref_sink(made);
    GstElement *source = cameras::element(shot.camera, problem);
    if (!source) {
        gst_object_unref(made);
        return nullptr;
    }
    gst_bin_add(GST_BIN(made), source);
    GstElement *in = gst_bin_get_by_name(GST_BIN(made), "in");
    const bool linked = gst_element_link(source, in);
    gst_object_unref(in);
    if (!linked) {
        *problem = QStringLiteral("it gives no pictures");
        gst_object_unref(made);
        return nullptr;
    }
    const auto listen = [&](const char *name, GstFlowReturn (*take)(GstAppSink *, gpointer)) {
        GstElement *sink = gst_bin_get_by_name(GST_BIN(made), name);
        GstAppSinkCallbacks callbacks = {};
        callbacks.new_sample = take;
        gst_app_sink_set_callbacks(GST_APP_SINK(sink), &callbacks, this, nullptr);
        gst_object_unref(sink);
    };
    listen("encoded", [](GstAppSink *sink, gpointer capture) {
        static_cast<Capture *>(capture)->takeEncoded(sink);
        return GST_FLOW_OK;
    });
    listen("seen", [](GstAppSink *sink, gpointer capture) {
        static_cast<Capture *>(capture)->takeSeen(sink);
        return GST_FLOW_OK;
    });
    return made;
}

void Capture::takeEncoded(GstAppSink *sink)
{
    GstSample *sample = gst_app_sink_pull_sample(sink);
    if (!sample)
        return;
    GstBuffer *buffer = gst_sample_get_buffer(sample);
    const bool key = !GST_BUFFER_FLAG_IS_SET(buffer, GST_BUFFER_FLAG_DELTA_UNIT);
    GstMapInfo map;
    // Before the first one of these nobody can see the others.
    if ((key || begun_) && gst_buffer_map(buffer, &map, GST_MAP_READ)) {
        const quint64 at = GST_BUFFER_PTS_IS_VALID(buffer) ? GST_BUFFER_PTS(buffer) / GST_MSECOND : 0;
        if (!begun_)
            begun_ = {clock_.start(), at};
        const quint64 ms = begun_->first + (at > begun_->second ? at - begun_->second : 0);
        clock_.sent(ms);
        Q_EMIT encoded(key, ms, QByteArray(reinterpret_cast<const char *>(map.data), qsizetype(map.size)));
        gst_buffer_unmap(buffer, &map);
        const QMutexLocker lock(&mutex_);
        came_ = true;
        news_.wakeAll();
    }
    gst_sample_unref(sample);
}

void Capture::takeSeen(GstAppSink *sink)
{
    GstSample *sample = gst_app_sink_pull_sample(sink);
    if (!sample)
        return;
    GstVideoInfo info;
    GstVideoFrame frame;
    if (unseen_ < 2 && gst_video_info_from_caps(&info, gst_sample_get_caps(sample)) && gst_video_frame_map(&frame, &info, gst_sample_get_buffer(sample), GST_MAP_READ)) {
        const QImage picture(static_cast<const uchar *>(GST_VIDEO_FRAME_PLANE_DATA(&frame, 0)), GST_VIDEO_FRAME_WIDTH(&frame), GST_VIDEO_FRAME_HEIGHT(&frame),
            GST_VIDEO_FRAME_PLANE_STRIDE(&frame, 0), QImage::Format_RGB32);
        ++unseen_;
        // People know themselves from the mirror. The others are not in one.
        Q_EMIT seen(mirrored_ ? picture.transformed(QTransform::fromScale(-1, 1)) : picture.copy());
        gst_video_frame_unmap(&frame);
    }
    gst_sample_unref(sample);
}
