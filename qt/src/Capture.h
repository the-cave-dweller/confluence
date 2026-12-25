// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Cameras.h"

#include <QElapsedTimer>
#include <QImage>
#include <QMutex>
#include <QObject>
#include <QWaitCondition>
#include <algorithm>
#include <atomic>
#include <memory>
#include <optional>

typedef struct _GstAppSink GstAppSink;

// A camera and the quarter turns its pictures get, clockwise.
struct Shot {
    Camera camera;
    int turns = 0;
    bool operator==(const Shot &) const = default;
};

// The camera of a call: its pictures as this side sees them, and encoded for
// the other one. Opening and closing one takes time, and one has to be closed
// before the next can be opened, so all of that is done on a thread of its own.
// The signals come from there, and those with pictures from the pipeline.
class Capture : public QObject
{
    Q_OBJECT
public:
    // The time of the pictures sent, in milliseconds. It goes on from one
    // camera to the next, as the other side takes one that is older than the
    // last for a late one.
    class Clock
    {
    public:
        Clock() { since_.start(); }
        // Where the pictures of a camera that starts now begin.
        quint64 start() const { return std::max(quint64(since_.elapsed()), last_ + 1); }
        void sent(quint64 at) { last_ = at; }

    private:
        QElapsedTimer since_;
        quint64 last_ = 0;
    };

    // It works until `finish`, and as long after as it takes to let go of the
    // camera.
    static std::shared_ptr<Capture> make();
    void finish();

    // Sends the pictures of a camera, instead of those of the one in use.
    // `before` is gone back to when it cannot be started. Gives the number that
    // what is told of it has.
    quint64 open(const Shot &shot, const std::optional<Shot> &before);
    // Lets go of the camera.
    void close();
    // Has the encoder make a picture that can be seen without those before.
    void askForKey();
    // One of the pictures of `seen` was shown. While too many wait for that
    // the next ones are dropped.
    void shown() { --unseen_; }

    // How long a camera has to give its first picture. Tests shorten it.
    static inline int patienceMs = 8'000;

Q_SIGNALS:
    // A picture for the other side, with its time. `key`: it needs none of
    // those before.
    void encoded(bool key, quint64 ms, const QByteArray &picture);
    // The same as this side sees it.
    void seen(const QImage &picture);
    // No more of them come for now.
    void paused();
    void opened(quint64 number);
    // `back`: the one before is in use again.
    void failed(quint64 number, bool back);
    // It stopped by itself, as one that is unplugged does.
    void lost();

private:
    struct Job {
        // Without one the camera is to be closed.
        std::optional<Shot> shot, before;
        quint64 number = 0;
    };
    enum Opening { Done, Overtaken, Failed };

    Capture() = default;
    void give(const Job &job);
    void work();
    // The next job. Without one there is a `problem` with the camera in use, or
    // nothing is to be done any more.
    std::optional<Job> next(QString *problem);
    // Starts a camera and waits until its pictures come.
    Opening start(const Shot &shot);
    void stop();
    void pause();
    GstElement *pipeline(const Shot &shot, QString *problem);
    void takeEncoded(GstAppSink *sink);
    void takeSeen(GstAppSink *sink);

    QMutex mutex_;
    QWaitCondition news_;
    // Of several that wait only the last one counts.
    std::optional<Job> job_;
    bool over_ = false, came_ = false;
    // Only the thread that works changes it.
    GstElement *running_ = nullptr;

    // Only for the thread that works: the other side may have pictures, and was
    // not told that no more come.
    bool sending_ = false;
    // Only for those of the pipeline, or while there is none.
    Clock clock_;
    // What the time of the first picture of this camera was, here and there.
    std::optional<std::pair<quint64, quint64>> begun_;
    bool mirrored_ = false;
    std::atomic<int> unseen_ = 0;

    // Only for whoever gives the jobs.
    quint64 numbers_ = 0;
};
