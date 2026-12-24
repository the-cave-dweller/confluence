// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QImage>
#include <QJsonArray>
#include <QJsonObject>
#include <QObject>
#include <QSet>
#include <QTimer>
#include <memory>

class Link;
class VideoLink;

// `Calls` in QML: the call on screen, one at a time. The daemon owns it and
// its sound; the pictures of a video call go through `VideoLink`.
class Calls : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool active READ active NOTIFY changed)
    Q_PROPERTY(QString name READ name NOTIFY changed)
    Q_PROPERTY(QString status READ status NOTIFY changed)
    Q_PROPERTY(bool ringing READ ringing NOTIFY changed)
    Q_PROPERTY(bool video READ video NOTIFY changed)
    Q_PROPERTY(bool muted READ muted NOTIFY changed)
    Q_PROPERTY(bool cameraOn READ cameraOn NOTIFY changed)
    // Whether there are pictures to show.
    Q_PROPERTY(bool seesRemote READ seesRemote NOTIFY changed)

public:
    explicit Calls(Link *link, QObject *parent = nullptr);
    ~Calls() override;

    bool active() const { return !call_.isEmpty(); }
    QString account() const { return call_["account"].toString(); }
    QString name() const { return call_["peer_name"].toString(); }
    QString status() const;
    bool ringing() const { return state() == QLatin1String("ringing"); }
    bool video() const { return call_["video"].toBool(); }
    bool muted() const { return call_["muted"].toBool(); }
    bool cameraOn() const { return call_["camera_on"].toBool(); }
    bool seesRemote() const { return seesRemote_; }
    // Whether the call on screen is with this chat.
    bool isFor(const QString &account, const QString &chat) const { return active() && call_["account"] == account && call_["chat"] == chat; }

    // The calls the daemon has now, after it was out of reach. One it has
    // reported since the connection was made is newer than this list.
    void replace(const QJsonArray &calls);
    Q_INVOKABLE void accept();
    // Declines a call that rings, ends any other.
    Q_INVOKABLE void hangUp();
    Q_INVOKABLE void mute(bool muted);
    Q_INVOKABLE void camera(bool on);

Q_SIGNALS:
    void changed();
    // `brief`: for what the user already knows and only wants confirmed.
    void toast(const QString &text, bool brief);
    void remotePicture(const QImage &picture);
    void localPicture(const QImage &picture);

private:
    QString state() const { return call_["state"]["state"].toString(); }
    void update(const QJsonObject &call);
    void end();
    void act(const QJsonObject &call, QJsonObject action);

    Link *link_;
    QJsonObject call_;
    QSet<QString> reported_;
    QTimer tick_;
    std::unique_ptr<VideoLink> pictures_;
    bool seesRemote_ = false;
};
