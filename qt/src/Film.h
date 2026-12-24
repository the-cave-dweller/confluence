// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QImage>
#include <QQuickItem>
#include <memory>

class QAudioOutput;
class QMediaPlayer;
class QVideoFrame;
class QVideoSink;

// Whether sound may go to a device: not where CONFLUENCE_AUDIO_SINK is in the
// environment, which tests set.
bool hasSound();

// A video file, played where the item is. It draws the pictures itself, so it
// needs no module of QML for them and shows them with any renderer. It stops
// when the item goes.
class FilmItem : public QQuickItem
{
    Q_OBJECT
    Q_PROPERTY(QString path READ path WRITE setPath NOTIFY pathChanged)
    Q_PROPERTY(bool playing READ playing NOTIFY playingChanged)
    Q_PROPERTY(qint64 position READ position NOTIFY positionChanged)
    Q_PROPERTY(qint64 length READ length NOTIFY lengthChanged)
    Q_PROPERTY(bool muted MEMBER muted_ WRITE setMuted NOTIFY mutedChanged)
    // Whether there is a picture to see yet.
    Q_PROPERTY(bool drawn READ drawn NOTIFY drawnChanged)
    Q_PROPERTY(Trouble trouble READ trouble NOTIFY troubleChanged)

public:
    enum class Trouble {
        None,
        // It can be read, and nothing here can decode it.
        Decoder,
        Other,
    };
    Q_ENUM(Trouble)

    explicit FilmItem(QQuickItem *parent = nullptr);
    ~FilmItem() override;

    QString path() const { return path_; }
    void setPath(const QString &path);
    bool playing() const;
    qint64 position() const;
    qint64 length() const;
    void setMuted(bool muted);
    bool drawn() const { return !picture_.isNull(); }
    Trouble trouble() const { return trouble_; }

    Q_INVOKABLE void play();
    Q_INVOKABLE void pause();
    // Inside what there is of it.
    Q_INVOKABLE void seek(qint64 to);

Q_SIGNALS:
    void pathChanged();
    void playingChanged();
    void positionChanged();
    void lengthChanged();
    void mutedChanged();
    void drawnChanged();
    void troubleChanged();

protected:
    QSGNode *updatePaintNode(QSGNode *node, UpdatePaintNodeData *) override;

private:
    // Longest a video plays without a picture before it counts as one that
    // cannot be played.
    static constexpr int BLIND_MS = 1500;

    void take(const QVideoFrame &frame);
    void fail(Trouble trouble, const QString &why);

    std::unique_ptr<QVideoSink> sink_;
    std::unique_ptr<QAudioOutput> sound_;
    std::unique_ptr<QMediaPlayer> player_;
    QString path_;
    QImage picture_;
    Trouble trouble_ = Trouble::None;
    bool muted_ = false, fresh_ = false;
    // Whether the file could be read.
    bool opened_ = false;
    // Where it plays from: what a jump leaves out was not played.
    qint64 from_ = 0;
};
