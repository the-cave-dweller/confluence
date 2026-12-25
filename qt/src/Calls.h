// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"
#include "Sight.h"
#include "Speaker.h"

#include <QElapsedTimer>
#include <QImage>
#include <QJsonArray>
#include <QJsonObject>
#include <QObject>
#include <QSet>
#include <QTimer>
#include <QVariantList>
#include <memory>

class Accounts;
class Link;
class Settings;
class VideoLink;

// `Calls` in QML: the call on screen, one at a time. The daemon owns it and
// its sound; the pictures of a video call go through `VideoLink`.
class Calls : public QObject
{
    Q_OBJECT
    // Whether a call goes on, or is about to.
    Q_PROPERTY(bool active READ active NOTIFY changed)
    // Whether its screen is there: the user can be elsewhere meanwhile, and it
    // says why the call ended.
    Q_PROPERTY(bool shown READ shown NOTIFY changed)
    // `ringing`: somebody calls, and it can be answered or not. `going`: it
    // goes on, or is about to. `over`; and nothing without a call.
    Q_PROPERTY(QString phase READ phase NOTIFY changed)
    Q_PROPERTY(QString name READ name NOTIFY changed)
    Q_PROPERTY(QString status READ status NOTIFY changed)
    // The file with the picture of who it is with, and the network it is on.
    Q_PROPERTY(QString face READ face NOTIFY changed)
    Q_PROPERTY(QString networkIcon READ networkIcon NOTIFY changed)
    Q_PROPERTY(QString networkName READ networkName NOTIFY changed)
    // It rings, here or at the other end.
    Q_PROPERTY(bool pulses READ pulses NOTIFY changed)
    // Whether to offer to place it once more.
    Q_PROPERTY(bool again READ again NOTIFY changed)
    Q_PROPERTY(bool video READ video NOTIFY changed)
    Q_PROPERTY(bool muted READ muted NOTIFY changed)
    Q_PROPERTY(bool cameraOn READ cameraOn NOTIFY changed)
    // Whether there are pictures of the peer to show, and of oneself.
    Q_PROPERTY(bool seesRemote READ seesRemote NOTIFY changed)
    Q_PROPERTY(bool seesOwn READ seesOwn NOTIFY changed)
    // [{id, name}], and the id of the one in use or about to be.
    Q_PROPERTY(QVariantList cameras READ cameras NOTIFY changed)
    Q_PROPERTY(QString camera READ camera NOTIFY changed)
    // Whether there is another one to go to, and whether that can be now.
    Q_PROPERTY(bool canFlip READ canFlip NOTIFY changed)
    Q_PROPERTY(bool mayFlip READ mayFlip NOTIFY changed)
    // One camera is being changed for another.
    Q_PROPERTY(bool changing READ changing NOTIFY changed)
    // Whether the sound can go to a loudspeaker, and whether it does.
    Q_PROPERTY(bool hasSpeaker READ hasSpeaker NOTIFY changed)
    Q_PROPERTY(bool speakerOn READ speakerOn NOTIFY changed)

public:
    // Without the others there is no picture nor network, and nothing is
    // remembered.
    explicit Calls(Link *link, Accounts *accounts = nullptr, ChatList *chats = nullptr, Settings *settings = nullptr, QObject *parent = nullptr);
    ~Calls() override;

    bool active() const { return !call_.isEmpty() && step_ != Over; }
    bool shown() const { return !call_.isEmpty() && !left_; }
    QString phase() const;
    QString account() const { return call_["account"].toString(); }
    QString name() const { return call_["peer_name"].toString(); }
    QString status() const;
    QString face() const { return chat()["avatar"].toString(); }
    QString networkIcon() const;
    QString networkName() const;
    bool ringing() const { return step_ == Going && state() == QLatin1String("ringing"); }
    bool pulses() const { return ringing() || (step_ == Going && state() == QLatin1String("dialing")); }
    bool again() const;
    bool video() const { return call_["video"].toBool(); }
    bool muted() const { return call_["muted"].toBool(); }
    bool cameraOn() const { return call_["camera_on"].toBool(); }
    bool seesRemote() const { return seesRemote_; }
    bool seesOwn() const { return sight_.open(); }
    QVariantList cameras() const;
    QString camera() const { return sight_.camera(); }
    bool canFlip() const { return video() && sight_.cameras().size() > 1; }
    bool mayFlip() const { return canFlip() && cameraOn() && pictures_ && !changing(); }
    bool changing() const { return sight_.changing(); }
    bool hasSpeaker() const { return active() && speaker_.on().has_value(); }
    bool speakerOn() const { return speaker_.on().value_or(false); }
    // Whether the screen stays when this chat is asked for: the call is with it
    // and still rings. An older daemon asks for the chat to bring the window up
    // for a call, also once it was answered.
    bool staysFor(const QString &account, const QString &chat) const;

    // The calls the daemon has now, after it was out of reach. One it has
    // reported since the connection was made is newer than this list.
    void replace(const QJsonArray &calls);
    // Whether a window with a call may not be closed: nothing would be left to
    // end it with. Its screen comes back instead.
    bool keepsWindow();

    Q_INVOKABLE void accept();
    // Declines a call that rings, ends any other, and takes away the screen of
    // one that is over.
    Q_INVOKABLE void hangUp();
    Q_INVOKABLE void mute(bool muted);
    Q_INVOKABLE void turnCamera(bool on);
    Q_INVOKABLE void turnSpeaker(bool on) { speaker_.turn(on); }
    // Goes to the camera on the other side, or to one by its id.
    Q_INVOKABLE void flip() { sight_.flip(); }
    Q_INVOKABLE void choose(const QString &id) { sight_.choose(id); }
    // Turns the pictures of the camera in use a quarter further.
    Q_INVOKABLE void rotate() { sight_.rotate(); }
    // Places the call once more: at once when it is over, or as soon as the
    // one that does not begin has ended.
    Q_INVOKABLE void callAgain();
    // Goes elsewhere and lets the call go on. One that rings has to be answered
    // or declined first.
    Q_INVOKABLE void leave();
    Q_INVOKABLE void comeBack();

    // How long the screen says why a call ended. Tests shorten it.
    static inline int saidMs = 3'000;

Q_SIGNALS:
    void changed();
    // A call is about to take the microphone and the screen: it is new, or it
    // begins now.
    void begins();
    // `brief`: for what the user already knows and only wants confirmed.
    void toast(const QString &text, bool brief);
    void remotePicture(const QImage &picture);
    void localPicture(const QImage &picture);

private:
    // How far the call on screen has come.
    enum Step {
        Going,
        // The user wants to place it again: it was hung up for that and is
        // about to end.
        Repeating,
        // It ended, and the next one was asked for.
        Placing,
        // The screen says why it ended.
        Over,
    };
    // A call that was hung up while it was being placed: the daemon had not told
    // of it yet, and it ends as soon as it does.
    struct Unwanted {
        // The screen it was asked for from.
        int turn;
        QString account, chat;
        // The one it was to come after, which is over.
        QString before;
        // Which one it is, once that is known.
        QString id;
        bool is(const QJsonObject &call) const;
    };
    QString state() const { return call_["state"]["state"].toString(); }
    // A chat by the id it has now, and the one the call is with.
    ChatKey called(const ChatKey &chat) const;
    ChatKey with() const;
    QJsonObject chat() const;
    // Whether another call may have the screen.
    bool isFree() const { return call_.isEmpty() || step_ == Placing || step_ == Over; }
    void update(const QJsonObject &call);
    // Gives a call the screen: a new one, or that of a call that is over.
    void open(const QJsonObject &call);
    // Applies what is new of the call on screen.
    void hear(const QJsonObject &call);
    void end();
    void place();
    // Whether a call is one that was given up. It has no screen and is ended.
    bool giveUp(const QJsonObject &call);
    void endUnwanted(const QString &account, const QString &id);
    // Takes the screen away, and goes on to a call that waits for it.
    void takeAway();
    void dismiss();
    void act(const QJsonObject &call, QJsonObject action);

    void startVideo();
    void stopVideo();
    void restCamera();
    // Has the camera be open while a video call with it on is on screen.
    void aim();

    Link *link_;
    Accounts *accounts_;
    ChatList *chats_;
    QJsonObject call_;
    Step step_ = Going;
    // Counts the calls that had the screen.
    int turn_ = 0;
    // The user is elsewhere. The camera was turned off for that, and comes back
    // with the screen.
    bool left_ = false, resting_ = false;
    // Since the call is about to begin.
    QElapsedTimer connecting_;
    // Calls that came during the one on screen. They have none, and are not
    // declined either: they go on ringing on the user's other devices.
    QList<QJsonObject> waiting_;
    QList<Unwanted> unwanted_;
    QSet<QString> reported_;
    QTimer tick_, said_;
    std::unique_ptr<VideoLink> pictures_;
    bool seesRemote_ = false;
    Sight sight_;
    Speaker speaker_;
};
