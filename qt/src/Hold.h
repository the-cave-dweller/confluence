// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QtTypes>
#include <algorithm>
#include <optional>

// The finger on the microphone, or the button of a mouse: a recording lasts for
// as long as it is held, and goes on by itself once it is locked. Nothing here
// knows of what is on screen, nor of what it records with. The GTK interface has
// the same.
namespace hold {

// A press shorter than this is a tap.
constexpr qint64 TAP_MS = 300;
// How far the finger goes to the left for the recording to be thrown away, and
// up for it to go on without the finger.
constexpr qreal TO_CANCEL = 100, TO_LOCK = 64;

// What the finger does with a recording.
struct Records {
    virtual ~Records() = default;
    // Whether there is one now.
    virtual bool start() = 0;
    virtual void send() = 0;
    virtual void cancel() = 0;
    // It goes on without the finger.
    virtual void lock() = 0;
};

// How much of the hint about sliding is seen while the finger is this far to
// the right of where it was put down.
constexpr qreal hint(qreal x)
{
    return std::clamp(1 + x / TO_CANCEL, 0.0, 1.0);
}

} // namespace hold

class Hold
{
public:
    // Times are in milliseconds, of any clock that does not go back.
    void press(qint64 at, hold::Records &recorder)
    {
        // Known before it starts, which shows it.
        since_ = at;
        if (!recorder.start())
            forget();
    }
    // The finger is so far from where it was put down: to the right, and down.
    void moves(qreal x, qreal y, hold::Records &recorder)
    {
        if (!isHeld())
            return;
        if (-x >= hold::TO_CANCEL) {
            forget();
            recorder.cancel();
        } else if (-y >= hold::TO_LOCK) {
            forget();
            recorder.lock();
        }
    }
    void release(qint64 at, hold::Records &recorder)
    {
        if (!isHeld())
            return;
        const bool tap = !lasts(at);
        forget();
        if (tap)
            recorder.lock();
        else
            recorder.send();
    }
    // Something else took the finger away. What was recorded is not lost, nor
    // sent without having been let go of.
    void lose(hold::Records &recorder)
    {
        if (!isHeld())
            return;
        forget();
        recorder.lock();
    }
    // What the finger does from here on is no matter of the recording.
    void forget() { since_.reset(); }

    bool isHeld() const { return since_.has_value(); }
    // Whether it is held for longer than a tap.
    bool lasts(qint64 now) const { return since_ && now - *since_ >= hold::TAP_MS; }

private:
    std::optional<qint64> since_;
};
