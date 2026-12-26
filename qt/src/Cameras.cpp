// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Cameras.h"

#include "Log.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QPointer>
#include <QRegularExpression>
#include <QThreadPool>
#include <algorithm>
#include <atomic>
#include <gst/gst.h>

namespace cameras {

namespace {

constexpr const char *ONE = "CONFLUENCE_CAMERA", *ALL = "CONFLUENCE_CAMERAS";

// Text that has to be given back.
QString taken(gchar *text)
{
    const QString out = QString::fromUtf8(text);
    g_free(text);
    return out;
}

QString property(const Seen &seen, const char *name)
{
    return seen.properties.value(QLatin1String(name));
}

// Whether pictures come out of it. Converters of the processor and
// placeholders are listed as sources of video too.
bool isCamera(const Seen &seen)
{
    const QStringList kinds = seen.kind.split(QLatin1Char('/'));
    return kinds.contains(QLatin1String("Video")) && kinds.contains(QLatin1String("Source"))
        && (seen.caps.contains(QLatin1String("video/x-raw")) || seen.caps.contains(QLatin1String("image/jpeg")));
}

// Whether it is told by PipeWire, and not by the kernel.
bool isShared(const Seen &seen)
{
    return !property(seen, "node.name").isEmpty() || !property(seen, "object.path").isEmpty();
}

// The file of the device in `/dev`.
QString pathOf(const Seen &seen)
{
    const QString path = property(seen, "api.v4l2.path");
    return path.isEmpty() ? property(seen, "device.path") : path;
}

// An id to sort by, in which `camera10` comes after `camera9`.
QString inOrder(const QString &id)
{
    QString out, digits;
    for (const QChar c : id + QChar()) {
        if (c >= QLatin1Char('0') && c <= QLatin1Char('9')) {
            digits += c;
            continue;
        }
        if (!digits.isEmpty())
            out += digits.rightJustified(12, QLatin1Char('0'));
        digits.clear();
        out += c;
    }
    return out;
}

Seen seenOf(GstDevice *device)
{
    Seen seen;
    seen.name = taken(gst_device_get_display_name(device));
    seen.kind = taken(gst_device_get_device_class(device));
    if (GstCaps *caps = gst_device_get_caps(device)) {
        for (guint i = 0; i < gst_caps_get_size(caps); ++i)
            seen.caps.append(QString::fromUtf8(gst_structure_get_name(gst_caps_get_structure(caps, i))));
        gst_caps_unref(caps);
    }
    if (GstStructure *properties = gst_device_get_properties(device)) {
        for (gint i = 0; i < gst_structure_n_fields(properties); ++i) {
            const gchar *name = gst_structure_nth_field_name(properties, guint(i));
            if (const gchar *value = gst_structure_get_string(properties, name))
                seen.properties.insert(QString::fromUtf8(name), QString::fromUtf8(value));
        }
        gst_structure_free(properties);
    }
    seen.device = std::shared_ptr<GstDevice>(device, [](GstDevice *it) { gst_object_unref(it); });
    return seen;
}

// What tells of the cameras of the system, started; nothing where it cannot.
GstDeviceMonitor *monitor()
{
    if (!startGStreamer())
        return nullptr;
    qCInfo(LOG) << "[cameras] asking the system for its cameras";
    GstDeviceMonitor *monitor = gst_device_monitor_new();
    gst_device_monitor_add_filter(monitor, "Video/Source", nullptr);
    if (gst_device_monitor_start(monitor))
        return monitor;
    qCWarning(LOG) << "[cameras] the system does not tell of its cameras";
    gst_object_unref(monitor);
    return nullptr;
}

void end(GstDeviceMonitor *monitor)
{
    gst_device_monitor_stop(monitor);
    gst_object_unref(monitor);
}

QList<Camera> listed(GstDeviceMonitor *monitor)
{
    QList<Seen> devices;
    GList *found = gst_device_monitor_get_devices(monitor);
    for (GList *at = found; at; at = at->next)
        devices.append(seenOf(GST_DEVICE(at->data)));
    g_list_free(found);
    return among(devices);
}

void log(const QList<Camera> &cameras)
{
    QStringList ids;
    for (const Camera &camera : cameras)
        ids.append(camera.id);
    qCInfo(LOG).noquote() << "[cameras] found:" << (ids.isEmpty() ? QStringLiteral("none") : ids.join(QStringLiteral(", ")));
}

std::optional<QList<Camera>> fromEnvironment()
{
    const auto variable = [](const char *name) { return qEnvironmentVariableIsSet(name) ? std::optional(qEnvironmentVariable(name)) : std::nullopt; };
    return given(variable(ONE), variable(ALL));
}

QThreadPool &pool()
{
    static auto *const pool = [] {
        auto *made = new QThreadPool;
        // Most of what they do is to wait.
        made->setMaxThreadCount(64);
        return made;
    }();
    return *pool;
}

} // namespace

QString idOf(const Seen &seen)
{
    for (const QString &id : {property(seen, "node.name"), property(seen, "object.path"), pathOf(seen)})
        if (!id.isEmpty())
            return id;
    return seen.name;
}

Camera::Facing facingOf(const Seen &seen)
{
    const QString location = property(seen, "api.libcamera.location");
    if (location == QLatin1String("front"))
        return Camera::Front;
    if (location == QLatin1String("back"))
        return Camera::Back;
    if (location == QLatin1String("external"))
        return Camera::Other;
    return facingOf(seen.name);
}

Camera::Facing facingOf(const QString &name)
{
    static const QRegularExpression between(QStringLiteral("[^\\p{L}\\p{N}]+"));
    const QStringList words = name.toLower().split(between);
    const auto has = [&](std::initializer_list<const char *> those) { return std::any_of(those.begin(), those.end(), [&](const char *word) { return words.contains(QLatin1String(word)); }); };
    if (has({"front", "user", "selfie", "frontal"}))
        return Camera::Front;
    if (has({"back", "rear", "environment", "trasera"}))
        return Camera::Back;
    return Camera::Other;
}

QList<Camera> among(const QList<Seen> &devices)
{
    const auto toldTwice = [&](const Seen &seen) {
        return !isShared(seen) && std::any_of(devices.begin(), devices.end(), [&](const Seen &other) {
            return isCamera(other) && isShared(other) && (other.name == seen.name || (!pathOf(seen).isEmpty() && pathOf(seen) == pathOf(other)));
        });
    };
    QList<Camera> cameras;
    for (const Seen &seen : devices)
        if (const QString id = idOf(seen); isCamera(seen) && !toldTwice(seen) && !find(cameras, id))
            cameras.append({id, seen.name, facingOf(seen), {}, seen.device, !seen.caps.contains(QLatin1String("video/x-raw"))});
    std::stable_sort(cameras.begin(), cameras.end(), [](const Camera &a, const Camera &b) { return inOrder(a.id) < inOrder(b.id); });
    return cameras;
}

const Camera *find(const QList<Camera> &cameras, const QString &id)
{
    const auto found = std::find_if(cameras.begin(), cameras.end(), [&](const Camera &camera) { return camera.id == id; });
    return found == cameras.end() ? nullptr : &*found;
}

static const Camera *facing(const QList<Camera> &cameras, Camera::Facing facing)
{
    const auto found = std::find_if(cameras.begin(), cameras.end(), [&](const Camera &camera) { return camera.facing == facing; });
    return found == cameras.end() ? nullptr : &*found;
}

const Camera *starting(const QList<Camera> &cameras, const QString &chosen, const QString &last)
{
    for (const Camera *camera : {find(cameras, chosen), find(cameras, last), facing(cameras, Camera::Front)})
        if (camera)
            return camera;
    return cameras.isEmpty() ? nullptr : &cameras.first();
}

const Camera *other(const QList<Camera> &cameras, const QString &current, const QString &back)
{
    const Camera *now = find(cameras, current);
    if (!now)
        return cameras.isEmpty() ? nullptr : &cameras.first();
    const Camera *across = nullptr;
    if (now->facing == Camera::Front) {
        const Camera *used = find(cameras, back);
        across = used && used->facing == Camera::Back ? used : facing(cameras, Camera::Back);
    } else if (now->facing == Camera::Back) {
        across = facing(cameras, Camera::Front);
    }
    if (!across)
        across = &cameras[(now - cameras.constData() + 1) % cameras.size()];
    return across == now ? nullptr : across;
}

QJsonObject used(const QString &id)
{
    return {{"last_camera", id}};
}

QJsonObject turned(const QString &id, int turns)
{
    // All the way round is as one that was never turned.
    return {{"rotation", QJsonObject{{id, turns % 4 ? QJsonValue(turns % 4) : QJsonValue()}}}};
}

std::optional<QList<Camera>> given(const std::optional<QString> &one, const std::optional<QString> &all)
{
    if (one)
        return QList<Camera>{{QLatin1String(ONE), *one, Camera::Other, *one, nullptr, false}};
    if (!all)
        return std::nullopt;
    QJsonParseError error;
    const QJsonDocument document = QJsonDocument::fromJson(all->toUtf8(), &error);
    if (!document.isArray())
        qCCritical(LOG).noquote() << "[cameras]" << ALL << "cannot be read:" << error.errorString();
    QList<Camera> cameras;
    const QJsonArray array = document.array();
    for (const QJsonValue &value : array) {
        const QString facing = value["facing"].toString();
        cameras.append({value["id"].toString(), value["name"].toString(),
            facing == QLatin1String("front") ? Camera::Front : facing == QLatin1String("back") ? Camera::Back : Camera::Other,
            value["source"].toString(), nullptr, false});
    }
    return cameras;
}

bool startGStreamer()
{
    static const bool started = [] {
        GError *error = nullptr;
        if (gst_init_check(nullptr, nullptr, &error))
            return true;
        qCWarning(LOG) << "[video] GStreamer does not start:" << (error ? error->message : "");
        g_clear_error(&error);
        return false;
    }();
    return started;
}

QString trouble(GstElement *pipeline)
{
    GstBus *bus = gst_element_get_bus(pipeline);
    GstMessage *message = gst_bus_pop_filtered(bus, GstMessageType(GST_MESSAGE_ERROR | GST_MESSAGE_EOS));
    gst_object_unref(bus);
    if (!message)
        return {};
    QString out = QStringLiteral("it gives nothing more");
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

GstElement *element(const Camera &camera, QString *problem)
{
    if (!camera.device) {
        GError *error = nullptr;
        GstElement *source = gst_parse_bin_from_description(camera.described.toUtf8().constData(), TRUE, &error);
        if (!error)
            return source;
        // It may have made something of it all the same.
        if (source)
            gst_object_unref(gst_object_ref_sink(source));
        *problem = QString::fromUtf8(error->message);
        g_error_free(error);
        return nullptr;
    }
    GstElement *source = gst_device_create_element(camera.device.get(), nullptr);
    if (!source) {
        *problem = QStringLiteral("the system does not give it");
        return nullptr;
    }
    if (!camera.jpeg)
        return source;
    GstElement *decoder = gst_element_factory_make("jpegdec", nullptr);
    if (!decoder) {
        gst_object_unref(gst_object_ref_sink(source));
        *problem = QStringLiteral("GStreamer has no jpegdec");
        return nullptr;
    }
    GstElement *both = gst_bin_new(nullptr);
    gst_bin_add_many(GST_BIN(both), source, decoder, nullptr);
    gst_element_link(source, decoder);
    GstPad *out = gst_element_get_static_pad(decoder, "src");
    gst_element_add_pad(both, gst_ghost_pad_new("src", out));
    gst_object_unref(out);
    return both;
}

QString described(const Camera &camera)
{
    return QStringLiteral("%1 (%2)").arg(camera.id, camera.device ? QString::fromUtf8(G_OBJECT_TYPE_NAME(camera.device.get())) : camera.described);
}

void aside(std::function<void()> work)
{
    pool().start(std::move(work));
}

bool settled(int ms)
{
    return pool().waitForDone(ms);
}

void list(QObject *context, std::function<void(const QList<Camera> &)> done)
{
    if (const auto cameras = fromEnvironment()) {
        done(*cameras);
        return;
    }
    // Brings the answer back to this thread. Only here is it known whether
    // `context` is still there.
    auto *bearer = new QObject;
    const QPointer<QObject> there(context);
    aside([bearer, there, done] {
        QList<Camera> cameras;
        if (GstDeviceMonitor *system = monitor()) {
            cameras = listed(system);
            end(system);
        }
        log(cameras);
        QMetaObject::invokeMethod(bearer, [bearer, there, done, cameras] {
            if (there)
                done(cameras);
            bearer->deleteLater();
        }, Qt::QueuedConnection);
    });
}

// Watches from another thread and tells this one.
struct Watch::Eye : QObject {
    Watch *watch = nullptr;
    std::atomic<bool> over = false;
};

Watch::Watch(QObject *parent)
    : QObject(parent)
{
    if (const auto cameras = fromEnvironment()) {
        cameras_ = *cameras;
        ready_ = true;
        return;
    }
    eye_ = std::shared_ptr<Eye>(new Eye, [](Eye *eye) { eye->deleteLater(); });
    eye_->watch = this;
    aside([eye = eye_] {
        const auto tell = [&eye](const QList<Camera> &cameras) {
            QMetaObject::invokeMethod(eye.get(), [eye, cameras] {
                if (eye->watch)
                    eye->watch->take(cameras);
            }, Qt::QueuedConnection);
        };
        GstDeviceMonitor *system = monitor();
        if (!system) {
            tell({});
            return;
        }
        GstBus *bus = gst_device_monitor_get_bus(system);
        constexpr auto CHANGES = GstMessageType(GST_MESSAGE_DEVICE_ADDED | GST_MESSAGE_DEVICE_REMOVED);
        // Those that were there from the start come by here as well.
        while (GstMessage *told = gst_bus_pop_filtered(bus, CHANGES))
            gst_message_unref(told);
        tell(listed(system));
        while (!eye->over) {
            GstMessage *told = gst_bus_timed_pop_filtered(bus, 200 * GST_MSECOND, CHANGES);
            if (!told)
                continue;
            gst_message_unref(told);
            tell(listed(system));
        }
        gst_object_unref(bus);
        end(system);
    });
}

Watch::~Watch()
{
    if (!eye_)
        return;
    eye_->watch = nullptr;
    eye_->over = true;
}

void Watch::take(const QList<Camera> &now)
{
    if (std::exchange(ready_, true) && now == cameras_)
        return;
    cameras_ = now;
    log(now);
    Q_EMIT changed();
}

} // namespace cameras
