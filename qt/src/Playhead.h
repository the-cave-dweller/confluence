// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <algorithm>
#include <cmath>

// Where something is that plays, between one report of the player and the next.
struct Playhead {
    // Guesses this far ahead at most: a player that says nothing any more does
    // not play.
    static constexpr double AHEAD_MS = 500;
    // A report that is less than this behind what is shown does not take the bars
    // back. They wait there.
    static constexpr double WAITS_MS = 300;
    // One redraw for each half pixel, between five and thirty a second.
    static constexpr double LEAST_MS = 33, MOST_MS = 200, STEP = 0.5;

    // In milliseconds, as last reported, and how long ago that was.
    double position = 0, length = 0, since = 0;
    double rate = 1;
    bool playing = false;

    // The part of it that was played, 0 to 1.
    double fraction() const
    {
        if (length <= 0)
            return 0;
        const double ahead = playing ? std::clamp(since, 0.0, AHEAD_MS) * rate : 0;
        return std::clamp((position + ahead) / length, 0.0, 1.0);
    }
    // The part to be shown when `shown` was the last one.
    double after(double shown) const
    {
        const double at = fraction(), behind = (shown - at) * length;
        return behind > 0 && behind < WAITS_MS ? shown : at;
    }
    // Whether a line so many pixels wide, which shows one part since so many
    // milliseconds, is to show another.
    static bool isDue(double shown, double now, double width, double ms)
    {
        return now != shown && ms >= LEAST_MS && (std::abs(now - shown) * width >= STEP || ms >= MOST_MS);
    }
};
