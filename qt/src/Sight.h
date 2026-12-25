// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Cameras.h"
#include "Capture.h"

#include <QHash>
#include <QObject>
#include <QTimer>
#include <QVariantList>
#include <memory>
#include <optional>

class Settings;
class VideoLink;

// The camera of the call on screen: which ones there are, which one is in use,
// and what the user makes of that. What it says here goes for one call; the
// settings remember the rest.
class Sight : public QObject
{
    Q_OBJECT
public:
    // Without `settings` nothing is remembered.
    explicit Sight(Settings *settings = nullptr, QObject *parent = nullptr);
    ~Sight() override;

    // Another call begins: nothing of the one before counts.
    void begin();
    // Whether it is to be known which cameras there are.
    void watch(bool on);
    // What carries the pictures; nothing while there is no such thing.
    void setVideo(VideoLink *video);
    // Whether the camera is to be open.
    void want(bool on);
    // What failed is worth another try.
    void tryAgain();

    const QList<Camera> &cameras() const;
    // The one in use, or about to be.
    QString camera() const;
    bool open() const { return open_.has_value(); }
    bool changing() const { return change_.has_value(); }

    // Goes to the camera across from the one in use, or to one by its id.
    void flip();
    void choose(const QString &id);
    // Turns the pictures of the one in use a quarter further.
    void rotate();

    // How long another camera has to take the place of one that stopped: the
    // system may tell a little later that this one was taken away. Tests
    // shorten it.
    static inline int replacedMs = 1'000;

Q_SIGNALS:
    void changed();
    void toast(const QString &text);
    // The one in use stopped by itself, and no other took its place.
    void gone();

private:
    // One that is being changed for another.
    struct Change {
        quint64 number;
        Shot shot;
    };
    // Has the camera be as it should: open while it is wanted, and the right
    // one.
    void aim();
    void hearOpened(quint64 number);
    void hearFailed(quint64 number, bool back);
    void hearLost();
    // Whether another one took the place of the one that stopped.
    void look();
    int turns(const QString &id) const;
    QString setting(const char *name) const;
    void remember(const QJsonObject &values);

    Settings *settings_;
    VideoLink *video_ = nullptr;
    std::unique_ptr<cameras::Watch> watch_;
    bool wanted_ = false;
    // The one of this call, by its id. The settings say it until there is one.
    QString chosen_;
    std::optional<Shot> open_;
    std::optional<Change> change_;
    // Did not start: it is not tried again by itself.
    std::optional<Shot> failed_;
    // The user was told that there is none.
    bool none_ = false;
    QTimer lost_;
    // Used last of those that face away from the user.
    QString back_;
    // Quarter turns the user gave that the settings do not have yet, or never
    // will.
    QHash<QString, int> turned_;
};
