// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Cameras.h"
#include "Programs.h"
#include "Tests.h"

#include <QSignalSpy>

using cameras::Seen;

// What tells GStreamer of the cameras of a system, here with a phone that has
// none of its own: they are patterns.
struct MadeUpDevice {
    GstDevice parent;
};
struct MadeUpDeviceClass {
    GstDeviceClass parent;
};
G_DEFINE_TYPE(MadeUpDevice, made_up_device, GST_TYPE_DEVICE)
static void made_up_device_init(MadeUpDevice *) { }
static void made_up_device_class_init(MadeUpDeviceClass *type)
{
    GST_DEVICE_CLASS(type)->create_element = [](GstDevice *, const gchar *name) { return gst_element_factory_make("videotestsrc", name); };
}
struct MadeUpProvider {
    GstDeviceProvider parent;
};
struct MadeUpProviderClass {
    GstDeviceProviderClass parent;
};
G_DEFINE_TYPE(MadeUpProvider, made_up_provider, GST_TYPE_DEVICE_PROVIDER)
static GstDeviceProvider *providing = nullptr;
static GstDevice *madeUp(const char *id, const char *name, const char *location)
{
    GstStructure *properties = gst_structure_new("properties", "node.name", G_TYPE_STRING, id, "api.libcamera.location", G_TYPE_STRING, location, nullptr);
    GstCaps *caps = gst_caps_from_string("video/x-raw");
    auto *device = GST_DEVICE(g_object_new(made_up_device_get_type(), "display-name", name, "device-class", "Video/Source", "caps", caps, "properties", properties, nullptr));
    gst_caps_unref(caps);
    gst_structure_free(properties);
    return device;
}
static void made_up_provider_init(MadeUpProvider *) { }
static void made_up_provider_class_init(MadeUpProviderClass *type)
{
    gst_device_provider_class_set_static_metadata(GST_DEVICE_PROVIDER_CLASS(type), "Made up", "Video/Source", "Cameras that are patterns", "Confluence");
    GST_DEVICE_PROVIDER_CLASS(type)->start = [](GstDeviceProvider *provider) -> gboolean {
        gst_device_provider_device_add(provider, madeUp("made.front", "Front Camera", "front"));
        gst_device_provider_device_add(provider, madeUp("made.back", "Back Camera", "back"));
        providing = provider;
        return TRUE;
    };
    GST_DEVICE_PROVIDER_CLASS(type)->stop = [](GstDeviceProvider *) { providing = nullptr; };
}

// Which cameras there are and which one is used, by what devices say about
// themselves. No device is looked at.
class CamerasTest : public QObject
{
    Q_OBJECT
    static Seen seen(const QString &name, const QStringList &caps, const QHash<QString, QString> &properties) { return {name, "Video/Source", caps, properties, nullptr}; }
    static Camera camera(const QString &id, Camera::Facing facing) { return {id, "The " + id, facing, id, nullptr, false}; }
    static QStringList ids(const QList<Camera> &cameras)
    {
        QStringList out;
        for (const Camera &camera : cameras)
            out.append(camera.id);
        return out;
    }
    static QStringList among(const QList<Seen> &devices) { return ids(cameras::among(devices)); }
    static QString id(const Camera *camera) { return camera ? camera->id : QStringLiteral("none"); }

    // What PipeWire tells of the cameras of a phone.
    static QList<Seen> phone()
    {
        const auto one = [](int n, const char *name, const char *location) {
            return seen(name, {"video/x-raw"}, {{"node.name", QStringLiteral("libcamera_input.camera%1").arg(n)}, {"object.path", QStringLiteral("libcamera:camera%1").arg(n)}, {"api.libcamera.location", location}});
        };
        return {one(1, "Front Camera", "front"), one(2, "Back Camera 2", "back"), one(0, "Back Camera 1", "back")};
    }
    // The same camera as the kernel tells of it.
    static Seen bridge(int n, const QString &name) { return seen(name, {"video/x-raw"}, {{"device.path", QStringLiteral("/dev/video%1").arg(n)}}); }

    static QStringList logged_;

private Q_SLOTS:
    void aCameraSaysWhereItFaces()
    {
        const auto of = [](const char *name, const char *location) { return cameras::facingOf(seen(name, {}, {{"api.libcamera.location", location}})); };
        QCOMPARE(of("Camera", "front"), Camera::Front);
        QCOMPARE(of("Camera", "back"), Camera::Back);
        QCOMPARE(of("Camera", "external"), Camera::Other);
        // What it says counts for more than what it is called.
        QCOMPARE(of("Front Camera", "back"), Camera::Back);
        QCOMPARE(of("Front Camera", "external"), Camera::Other);
        QCOMPARE(of("Front Camera", ""), Camera::Front);
    }

    void aNameTellsWhereACameraFaces()
    {
        for (const char *name : {"Front Camera", "camera facing user", "Selfie", "Cámara frontal", "USER-facing"})
            QCOMPARE(cameras::facingOf(QString::fromUtf8(name)), Camera::Front);
        for (const char *name : {"Back Camera 1", "Rear", "environment", "Cámara trasera"})
            QCOMPARE(cameras::facingOf(QString::fromUtf8(name)), Camera::Back);
        // Only whole words count.
        for (const char *name : {"HD Webcam C920", "Feedback Cam", "", "Superuser 3000"})
            QCOMPARE(cameras::facingOf(QString::fromUtf8(name)), Camera::Other);
    }

    void aCameraHasAnIdThatStays()
    {
        const auto of = [](const QHash<QString, QString> &properties) { return cameras::idOf(seen("Webcam", {"video/x-raw"}, properties)); };
        QCOMPARE(of({{"object.path", "libcamera:camera0"}, {"node.name", "libcamera_input.camera0"}, {"device.path", "/dev/video0"}}), "libcamera_input.camera0");
        QCOMPARE(of({{"object.path", "libcamera:camera0"}, {"device.path", "/dev/video0"}}), "libcamera:camera0");
        QCOMPARE(of({{"device.path", "/dev/video0"}}), "/dev/video0");
        QCOMPARE(of({{"node.name", ""}, {"device.path", "/dev/video0"}}), "/dev/video0");
        QCOMPARE(of({}), "Webcam");
    }

    void aCameraToldOfTwiceIsListedOnce()
    {
        // The kernel has the same cameras, by the same names.
        const QList<Seen> all = QList<Seen>{bridge(5, "Back Camera 1"), bridge(6, "Front Camera")} + phone() + QList<Seen>{bridge(7, "Back Camera 2")};
        const QList<Camera> cameras = cameras::among(all);
        QCOMPARE(ids(cameras), QStringList({"libcamera_input.camera0", "libcamera_input.camera1", "libcamera_input.camera2"}));
        QCOMPARE(cameras[0].facing, Camera::Back);
        QCOMPARE(cameras[1].facing, Camera::Front);
        QCOMPARE(cameras[2].facing, Camera::Back);
        // By another name, but with the same file.
        const Seen shared = seen("Webcam (V4L2)", {"video/x-raw"}, {{"node.name", "v4l2_input.usb"}, {"api.v4l2.path", "/dev/video0"}});
        QCOMPARE(among({bridge(0, "Webcam"), shared}), QStringList("v4l2_input.usb"));
        // Without PipeWire those of the kernel do.
        QCOMPARE(among(all.first(2)), QStringList({"/dev/video5", "/dev/video6"}));
        // Two of the same make are two cameras.
        const auto twin = [](const char *node) { return seen("Webcam", {"video/x-raw"}, {{"node.name", node}}); };
        QCOMPARE(among({twin("usb-2"), twin("usb-1"), twin("usb-2")}), QStringList({"usb-1", "usb-2"}));
    }

    void whatGivesNoPicturesIsNoCamera()
    {
        const auto at = [](const char *path, const QStringList &caps) { return seen(path, caps, {{"device.path", path}}); };
        Seen sound = at("/dev/snd", {"video/x-raw"});
        sound.kind = "Audio/Source";
        const QList<Camera> cameras = cameras::among({at("/dev/video0", {"video/x-h264"}), at("/dev/video1", {}), at("/dev/video2", {"video/x-raw", "image/jpeg"}), at("/dev/video10", {"image/jpeg"}), sound});
        QCOMPARE(ids(cameras), QStringList({"/dev/video2", "/dev/video10"}));
        QVERIFY(!cameras[0].jpeg);
        QVERIFY(cameras[1].jpeg);
    }

    void aCallStartsWithTheCameraThatWasChosenOrUsed()
    {
        const QList<Camera> three{camera("back", Camera::Back), camera("front", Camera::Front), camera("wide", Camera::Back)};
        const auto of = [](const QList<Camera> &cameras, const char *chosen, const char *last) { return id(cameras::starting(cameras, chosen, last)); };
        QCOMPARE(of(three, "wide", "back"), "wide");
        // One that is not there is as none.
        QCOMPARE(of(three, "gone", "back"), "back");
        QCOMPARE(of(three, "last", "wide"), "wide");
        QCOMPARE(of(three, "last", "gone"), "front");
        // Without the setting, as with a daemon that has none.
        QCOMPARE(of(three, "", ""), "front");
        QCOMPARE(of(three.first(1), "last", ""), "back");
        QCOMPARE(of(three.first(1), "gone", "front"), "back");
        QCOMPARE(of({camera("a", Camera::Other), camera("b", Camera::Other)}, "last", ""), "a");
        QCOMPARE(of({}, "front", "front"), "none");
    }

    void aTapGoesToTheOtherSide()
    {
        const auto of = [](const QList<Camera> &cameras, const char *current, const char *back) { return id(cameras::other(cameras, current, back)); };
        const QList<Camera> three{camera("back", Camera::Back), camera("front", Camera::Front), camera("wide", Camera::Back)};
        QCOMPARE(of(three.first(1), "back", ""), "none");
        QCOMPARE(of({}, "back", ""), "none");
        // Two of them take turns.
        QCOMPARE(of(three.first(2), "back", ""), "front");
        QCOMPARE(of(three.first(2), "front", "back"), "back");
        // With three, the second one at the back only comes when it was the
        // last one used there.
        QCOMPARE(of(three, "front", ""), "back");
        QCOMPARE(of(three, "back", "back"), "front");
        QCOMPARE(of(three, "wide", "wide"), "front");
        QCOMPARE(of(three, "front", "wide"), "wide");
        QCOMPARE(of(three, "front", "gone"), "back");
        QCOMPARE(of(three, "front", "front"), "back");
        // Those of a desktop come one after the other.
        const QList<Camera> desk{camera("a", Camera::Other), camera("b", Camera::Other), camera("c", Camera::Other)};
        QCOMPARE(of(desk, "a", ""), "b");
        QCOMPARE(of(desk, "b", ""), "c");
        QCOMPARE(of(desk, "c", ""), "a");
        QCOMPARE(of(desk.first(1), "a", ""), "none");
        // Nothing across: the next one.
        QCOMPARE(of({three[0], three[2]}, "back", ""), "wide");
        // The one in use was taken away.
        QCOMPARE(of(three, "gone", ""), "back");
    }

    void aFlipLeavesTheCameraOfTheSettingsAlone()
    {
        QCOMPARE(cameras::used("libcamera_input.camera1"), (QJsonObject{{"last_camera", "libcamera_input.camera1"}}));
    }

    void eachCameraHasItsTurns()
    {
        QCOMPARE(cameras::turned("a.b", 2), (QJsonObject{{"rotation", QJsonObject{{"a.b", 2}}}}));
        // All the way round is as never turned.
        QCOMPARE(cameras::turned("a.b", 4), (QJsonObject{{"rotation", QJsonObject{{"a.b", QJsonValue()}}}}));
    }

    void theEnvironmentCanGiveTheCameras()
    {
        QVERIFY(!cameras::given({}, {}));
        const QString two = R"([{"id": "f", "name": "Front", "facing": "front", "source": "videotestsrc pattern=ball"}, {"id": "u", "name": "USB", "source": "videotestsrc"}])";
        const QList<Camera> cameras = *cameras::given({}, two);
        QCOMPARE(ids(cameras), QStringList({"f", "u"}));
        QCOMPARE(cameras[0].facing, Camera::Front);
        QCOMPARE(cameras[1].facing, Camera::Other);
        QCOMPARE(cameras[0].described, "videotestsrc pattern=ball");
        // One described by itself is all there is.
        const QList<Camera> one = *cameras::given("videotestsrc", two);
        QCOMPARE(one.size(), 1);
        QCOMPARE(one[0].described, "videotestsrc");
        // What cannot be read is no reason to ask the system.
        QTest::ignoreMessage(QtCriticalMsg, QRegularExpression("cannot be read"));
        QCOMPARE(cameras::given({}, "nonsense"), QList<Camera>());
        QCOMPARE(cameras::given({}, "[]"), QList<Camera>());
    }

    // Nothing is asked of the system then: they are known at once.
    void whatTheEnvironmentGivesIsKnownFromTheStart()
    {
        qputenv("CONFLUENCE_CAMERAS", R"([{"id": "f", "name": "Front", "source": "videotestsrc"}])");
        const auto before = qInstallMessageHandler([](QtMsgType, const QMessageLogContext &, const QString &message) { logged_.append(message); });
        QStringList listed;
        cameras::list(this, [&](const QList<Camera> &cameras) { listed = ids(cameras); });
        const cameras::Watch watch;
        const bool ready = watch.ready();
        qputenv("CONFLUENCE_CAMERA", "videotestsrc pattern=ball");
        const cameras::Watch one;
        qunsetenv("CONFLUENCE_CAMERA");
        qputenv("CONFLUENCE_CAMERAS", "[]");
        const bool settled = cameras::settled(0);
        qInstallMessageHandler(before);
        QVERIFY(ready);
        QVERIFY(settled);
        QCOMPARE(listed, QStringList("f"));
        QCOMPARE(ids(watch.cameras()), QStringList("f"));
        QCOMPARE(ids(one.cameras()), QStringList("CONFLUENCE_CAMERA"));
        QCOMPARE(logged_, QStringList());
    }

    void theSystemTellsOfItsCameras()
    {
        if (!withoutDevices())
            QSKIP("GStreamer lacks a plugin here");
        qunsetenv("CONFLUENCE_CAMERAS");
        const auto back = qScopeGuard([] { qputenv("CONFLUENCE_CAMERAS", "[]"); });
        std::optional<QList<Camera>> found;
        const auto look = [&] {
            found.reset();
            cameras::list(this, [&](const QList<Camera> &cameras) { found = cameras; });
            // Never on this thread: a camera may take its time to answer.
            return !found && QTest::qWaitFor([&] { return found.has_value(); }, 10'000);
        };
        // None of the plugins of this test knows any.
        QVERIFY(look());
        QCOMPARE(ids(*found), QStringList());

        QVERIFY(gst_device_provider_register(nullptr, "madeupprovider", GST_RANK_PRIMARY, made_up_provider_get_type()));
        QVERIFY(look());
        QCOMPARE(ids(*found), QStringList({"made.back", "made.front"}));
        QCOMPARE(found->first().facing, Camera::Back);
        QCOMPARE(found->first().name, "Back Camera");
        QVERIFY(!found->first().jpeg);
        QCOMPARE(cameras::described(found->first()), "made.back (MadeUpDevice)");
        QString problem;
        GstElement *source = cameras::element(found->first(), &problem);
        QVERIFY2(source, qPrintable(problem));
        gst_object_unref(gst_object_ref_sink(source));

        // During a call one comes, and one goes.
        {
            cameras::Watch watch;
            QVERIFY(!watch.ready());
            QSignalSpy changed(&watch, &cameras::Watch::changed);
            QTRY_VERIFY(watch.ready());
            QCOMPARE(ids(watch.cameras()), QStringList({"made.back", "made.front"}));
            QCOMPARE(changed.size(), 1);
            QVERIFY(providing);
            GstDevice *usb = madeUp("made.usb", "Webcam", "external");
            gst_object_ref_sink(usb);
            gst_device_provider_device_add(providing, usb);
            QTRY_COMPARE(ids(watch.cameras()), QStringList({"made.back", "made.front", "made.usb"}));
            QCOMPARE(watch.cameras().last().facing, Camera::Other);
            gst_device_provider_device_remove(providing, usb);
            gst_object_unref(usb);
            QTRY_COMPARE(ids(watch.cameras()), QStringList({"made.back", "made.front"}));
            QCOMPARE(changed.size(), 3);
        }
        // Nobody listens any more.
        QVERIFY(cameras::settled(5'000));
        QVERIFY(!providing);
    }
};
QStringList CamerasTest::logged_;

CONFLUENCE_TEST(CamerasTest, "cameras")
#include "cameras.moc"
