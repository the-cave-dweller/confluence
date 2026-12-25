// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QObject>
#include <QTimer>

class Calls;
class Player;
class QWindow;
struct PlayState;

// Playing on with the window closed: the window is hidden instead, and the
// program ends when nothing plays any more. Whoever opens the program
// meanwhile gets the window back. With a call it stays.
class Background : public QObject
{
    Q_OBJECT
public:
    // What to do with a program whose window is closed.
    enum class Unseen {
        // Something plays, or is about to.
        Stays,
        // It is paused: it stays for a while, as the controls of the shell can
        // still have it go on.
        Waits,
        Ends,
    };
    static Unseen unseen(const PlayState &state);

    Background(QWindow *window, Player *player, Calls *calls, QObject *parent = nullptr);
    bool eventFilter(QObject *object, QEvent *event) override;

Q_SIGNALS:
    // The window is out of sight, and the program goes on.
    void hidden();
    // No window is open, and nothing plays any more.
    void over();

private:
    void follow();

    QWindow *window_;
    Player *player_;
    Calls *calls_;
    QTimer patience_;
    bool away_ = false;
};
