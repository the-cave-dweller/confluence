// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QHash>
#include <QJsonObject>
#include <QList>
#include <QObject>
#include <QStringList>
#include <functional>
#include <memory>
#include <optional>

typedef struct _GstDevice GstDevice;
typedef struct _GstElement GstElement;

// The cameras of the machine: which there are, where each one faces, and which
// one a call uses. Listing them opens none.
struct Camera {
    enum Facing {
        // The user, who looks at the screen.
        Front,
        // Away from the user.
        Back,
        // A camera beside the machine, or one that does not say.
        Other,
    };
    // The same every time, also in the settings.
    QString id, name;
    Facing facing = Other;
    // Where its pictures come from: the description of a pipeline, or else a
    // device of the system. Some of those give JPEG pictures only.
    QString described;
    std::shared_ptr<GstDevice> device;
    bool jpeg = false;
    bool operator==(const Camera &) const = default;
};

namespace cameras {

// What a device of the system says about itself.
struct Seen {
    // `kind` is what sort of device it is, such as `Video/Source`.
    QString name, kind;
    // The kinds of what it gives, such as `video/x-raw`.
    QStringList caps;
    QHash<QString, QString> properties;
    std::shared_ptr<GstDevice> device;
};

QString idOf(const Seen &seen);
Camera::Facing facingOf(const Seen &seen);
// Where a camera of this name faces.
Camera::Facing facingOf(const QString &name);
// The cameras among some devices, each once and in the order of their ids.
// PipeWire and the kernel both tell of the same camera: the one of PipeWire is
// kept, which also works where the device itself is out of reach.
QList<Camera> among(const QList<Seen> &devices);
// The one of an id, or nothing.
const Camera *find(const QList<Camera> &cameras, const QString &id);

// The camera a call starts with: `chosen` in the settings for that, else the
// one used `last`, else the first one that faces the user, else the first.
// Nothing where there is none.
const Camera *starting(const QList<Camera> &cameras, const QString &chosen, const QString &last);
// The camera a tap on the button goes to: from one that faces the user to one
// that faces away, `back` when it is there, and the other way round. Where the
// cameras do not say how they face, it is the next of the list. Nothing where
// there is no other.
const Camera *other(const QList<Camera> &cameras, const QString &current, const QString &back);

// What the settings are told of the group `calls` once a camera is in use: the
// one that the user wants calls to start with is another setting, and stays. And
// once the user turned the pictures of one, in quarter turns.
QJsonObject used(const QString &id);
QJsonObject turned(const QString &id, int turns);

// The cameras the environment gives instead of those of the system:
// `CONFLUENCE_CAMERA`, the description of a pipeline that stands for the only
// one, or `CONFLUENCE_CAMERAS`, a JSON array of {id, name, facing, source}.
// With either of them the system is not asked at all.
std::optional<QList<Camera>> given(const std::optional<QString> &one, const std::optional<QString> &all);

// Gets GStreamer ready to be used. It is done once, and takes its time then:
// not for the thread of the window.
bool startGStreamer();
// What a pipeline reported to have gone wrong, if anything. That it came to its
// end is that, too: a camera or a microphone has none.
QString trouble(GstElement *pipeline);
// The part of a pipeline that gives the pictures of a camera, or nothing and
// the reason. Whoever calls this owns it as anything that floats.
GstElement *element(const Camera &camera, QString *problem);
// What a camera is, for the log.
QString described(const Camera &camera);

// Where what takes its time with cameras is done. It is not waited for when
// the program ends: a driver may hang.
void aside(std::function<void()> work);
// Waits until nothing of it is left, for tests and at the end of the program.
bool settled(int ms);

// Asks for the cameras there are now. The system is asked once and left alone.
// `done` is not called once `context` is gone.
void list(QObject *context, std::function<void(const QList<Camera> &)> done);

// Knows the cameras there are, also when one comes or goes, for as long as it
// is there.
class Watch : public QObject
{
    Q_OBJECT
public:
    explicit Watch(QObject *parent = nullptr);
    ~Watch() override;
    // Whether it is known yet which there are.
    bool ready() const { return ready_; }
    const QList<Camera> &cameras() const { return cameras_; }

Q_SIGNALS:
    // They are known, or not the same any more. Where the environment gives
    // them they are known from the start and this never comes.
    void changed();

private:
    struct Eye;
    void take(const QList<Camera> &now);

    QList<Camera> cameras_;
    bool ready_ = false;
    // Lives on, on another thread, until it notices that this is gone.
    std::shared_ptr<Eye> eye_;
};

} // namespace cameras
