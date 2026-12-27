// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QElapsedTimer>
#include <QFuture>
#include <QImage>
#include <QList>
#include <QQuickItem>
#include <QTimer>
#include <functional>
#include <memory>

// The pictures of an animated sticker, small and no more than are seen: made
// once, on another thread, for all the copies that play, and gone with the last
// of those.
class Reel : public QObject
{
    Q_OBJECT
public:
    // The longest side of a picture, in pixels.
    static constexpr int SIDE = 192;
    // One picture for each so many milliseconds, thirty a second.
    static constexpr int STEP_MS = 33;
    // So many at most, which is 18 MB. One that lasts longer has fewer of them a
    // second.
    static constexpr int MOST = 120;

    struct Shot {
        QImage picture;
        // Milliseconds.
        int stays = 0;
    };
    // Which of the pictures of a file are kept. Each that is left out lengthens
    // the one before it, so that all of it takes as long as it did.
    class Cut
    {
    public:
        // Whether the next one is kept. Only then its picture is looked at.
        bool takes() const { return shots_.isEmpty() || time_ >= due_; }
        void add(const QImage &picture, int stays);
        QList<Shot> done();

    private:
        QList<Shot> shots_;
        int step_ = STEP_MS, time_ = 0, due_ = 0;
    };
    static QList<Shot> read(const QString &path, const std::function<bool()> &isGivenUp = {});

    // The one that others play already, or a new one.
    static std::shared_ptr<Reel> of(const QString &path);
    ~Reel() override;

    // Empty until they came. A file that has nothing to play has one or none.
    const QList<Shot> &shots() const { return shots_; }

Q_SIGNALS:
    void came();

private:
    explicit Reel(const QString &path);

    QFuture<QList<Shot>> reading_;
    QList<Shot> shots_;
};

// A sticker that plays from when it is made until it goes: whole, in the middle
// of the item.
class ReelItem : public QQuickItem
{
    Q_OBJECT
    Q_PROPERTY(QString path READ path WRITE setPath NOTIFY pathChanged)
    // Whether there is a picture to see yet.
    Q_PROPERTY(bool drawn READ drawn NOTIFY drawnChanged)
    // Of the picture on screen, in pixels, and which one it is.
    Q_PROPERTY(QSize frame READ frame NOTIFY shotChanged)
    Q_PROPERTY(int shot READ shot NOTIFY shotChanged)
public:
    explicit ReelItem(QQuickItem *parent = nullptr);
    QString path() const { return path_; }
    void setPath(const QString &path);
    bool drawn() const { return reel_ && reel_->shots().size() > 1; }
    QSize frame() const { return drawn() ? reel_->shots()[shot_].picture.size() : QSize(); }
    int shot() const { return shot_; }

Q_SIGNALS:
    void pathChanged();
    void drawnChanged();
    void shotChanged();
    // It begins again.
    void turned();

protected:
    QSGNode *updatePaintNode(QSGNode *node, UpdatePaintNodeData *) override;

private:
    void begin();
    void next();

    QString path_;
    std::shared_ptr<Reel> reel_;
    int shot_ = 0;
    // Since it began, and when the picture on screen is over by that.
    QElapsedTimer clock_;
    qint64 due_ = 0;
    QTimer timer_;
    bool fresh_ = false;
};
