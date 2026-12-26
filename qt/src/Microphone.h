// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QList>
#include <QMutex>
#include <QObject>
#include <QString>
#include <QWaitCondition>
#include <memory>

typedef struct _GstAppSink GstAppSink;
typedef struct _GstElement GstElement;

// The microphone, and the file with what it hears: Opus in Ogg. What it hears is
// written ten times a second and at once, so that the file can be played as far
// as it got while the microphone rests.
//
// A sound server may take its time to open a microphone, and to let go of it.
// That is waited for on a thread of its own, from which the signals come.
class Microphone : public QObject
{
    Q_OBJECT
public:
    // Opens it, or the element of GStreamer that CONFLUENCE_MICROPHONE names
    // instead. It works until `finish` or `drop`. The file is there already.
    static std::shared_ptr<Microphone> open(const QString &path);

    // It hears nothing for a while, and goes on in the same file after that.
    void rest() { ask(Rests); }
    void goOn() { ask(Runs); }
    // The file gets its end.
    void finish() { ask(Ends); }
    // The file is not wanted any more.
    void drop() { ask(Gone); }
    // Whether it is all over within this time.
    bool waitForEnd(int ms);

    // How much was heard, without the times it rested.
    qint64 elapsed() const;
    // How loud each tenth of a second of that was, 0 to 100.
    QList<int> levels() const;
    // GStreamer has not what makes the file.
    bool lacks() const;

    // How long it may give no sound, at first or later on, while it is to hear.
    static inline int patienceMs = 8'000;

Q_SIGNALS:
    // It hears nothing any more, and what it heard so far can be played.
    void rested();
    // Its work is over: it was asked for that, or cannot go on.
    void ended();

private:
    enum Wish { Runs, Rests, Ends, Gone };

    Microphone() = default;
    void ask(Wish wish);
    void work(const QString &path);
    // Another thing it is to do, or `now` when there is none for a while.
    Wish next(Wish now);
    void hear(GstAppSink *sink);
    void end(GstElement *pipeline);

    mutable QMutex mutex_;
    QWaitCondition news_;
    Wish wish_ = Runs;
    bool over_ = false, lacks_ = false;
    qint64 samples_ = 0;
    QList<int> levels_;

    // Only for who hears: the stretch that is not over yet.
    double sum_ = 0;
    int count_ = 0;
};
