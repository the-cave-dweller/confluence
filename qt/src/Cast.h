// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QElapsedTimer>
#include <QList>
#include <QObject>
#include <QPointer>
#include <QQuickItem>
#include <QTimer>
#include <optional>

// `Cast` in QML: which animated pictures play. A few at once, and only those
// that can be seen; a picture that does not play holds nothing but its first
// frame. Each one that is animated joins, says in `wants` whether it would play
// if it could, and is told in `chosen` whether it does.
//
// It looks again when something happened, and never by the clock.
class Cast : public QObject
{
    Q_OBJECT
public:
    explicit Cast(QObject *parent = nullptr);

    // Playing at once.
    static constexpr int MOST = 3;
    // How often it looks at most while a list is scrolled.
    static constexpr int AGAIN_MS = 120;

    struct Actor {
        // The user opened it to look at it: it goes first, wherever it is.
        bool opened = false;
        bool wants = false;
        // Where its middle is in what it is scrolled in, and how high that is.
        // Without one all of it is in sight.
        double middle = 0;
        std::optional<double> room;
        bool isSeen() const { return opened || !room || (middle >= 0 && middle <= *room); }
    };
    // Who plays: those that were opened, and then the lowest ones, which are the
    // newest messages.
    static QList<bool> choose(const QList<Actor> &actors);

    Q_INVOKABLE void join(QQuickItem *picture);
    Q_INVOKABLE void leave(QQuickItem *picture);
    // Something is another way than it was: soon it looks at all of them.
    Q_SLOT void look();

private:
    struct Player {
        QPointer<QQuickItem> picture;
        // What it is scrolled in.
        QPointer<QQuickItem> view;
    };
    void cast();
    void find(Player &player);

    QList<Player> players_;
    QTimer wait_;
    QElapsedTimer since_;
};
