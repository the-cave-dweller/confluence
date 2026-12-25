// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "QrCode.h"

#include <QImage>
#include <QPainterPath>
#include <QQuickPaintedItem>

class Calls;

// How much of something is done, around a button. With a negative `progress`
// it is a piece of the ring, to be turned.
class RingItem : public QQuickPaintedItem
{
    Q_OBJECT
    Q_PROPERTY(qreal progress MEMBER progress_ NOTIFY repaint)
    Q_PROPERTY(QColor color MEMBER color_ NOTIFY repaint)
    Q_PROPERTY(qreal thickness MEMBER thickness_ NOTIFY repaint)
public:
    explicit RingItem(QQuickItem *parent = nullptr);
    void paint(QPainter *painter) override;
Q_SIGNALS:
    void repaint();

private:
    qreal progress_ = 0, thickness_ = 3;
    QColor color_;
};

// A dashed frame with round corners.
class DashesItem : public QQuickPaintedItem
{
    Q_OBJECT
    Q_PROPERTY(qreal radius MEMBER radius_ NOTIFY repaint)
    Q_PROPERTY(QColor color MEMBER color_ NOTIFY repaint)
public:
    explicit DashesItem(QQuickItem *parent = nullptr);
    void paint(QPainter *painter) override;
Q_SIGNALS:
    void repaint();

private:
    qreal radius_ = 0;
    QColor color_;
};

// The tail of a bubble, which goes on from its lowest corner towards who sent
// it: to the right for the user's own.
class TailItem : public QQuickPaintedItem
{
    Q_OBJECT
    Q_PROPERTY(bool mine MEMBER mine_ NOTIFY repaint)
    Q_PROPERTY(QColor color MEMBER color_ NOTIFY repaint)
public:
    // How far it reaches, which is what there is between a bubble and a face,
    // and how high it is.
    static constexpr int WIDTH = 6, HEIGHT = 13;
    explicit TailItem(QQuickItem *parent = nullptr);
    static QPainterPath shape(bool mine);
    void paint(QPainter *painter) override;
Q_SIGNALS:
    void repaint();

private:
    bool mine_ = false;
    QColor color_;
};

// A QR code, dark on white whatever the theme.
class QrItem : public QQuickPaintedItem
{
    Q_OBJECT
    Q_PROPERTY(QString text MEMBER text_ WRITE setText NOTIFY textChanged)
    Q_PROPERTY(bool valid READ valid NOTIFY textChanged)
public:
    using QQuickPaintedItem::QQuickPaintedItem;
    void setText(const QString &text);
    bool valid() const { return code_.side > 0; }
    void paint(QPainter *painter) override;
Q_SIGNALS:
    void textChanged();

private:
    QString text_;
    QrCode code_;
};

// The pictures of a call: the peer's, or the camera's when `local`.
class VideoItem : public QQuickPaintedItem
{
    Q_OBJECT
    Q_PROPERTY(bool local MEMBER local_ NOTIFY localChanged)
    Q_PROPERTY(qreal radius MEMBER radius_ NOTIFY radiusChanged)
    // Whether the pictures are higher than wide.
    Q_PROPERTY(bool upright READ upright NOTIFY uprightChanged)
public:
    explicit VideoItem(QQuickItem *parent = nullptr);
    bool upright() const { return picture_.height() > picture_.width(); }
    static void setCalls(Calls *calls) { calls_ = calls; }
    void paint(QPainter *painter) override;
Q_SIGNALS:
    void localChanged();
    void radiusChanged();
    void uprightChanged();

private:
    void take(bool local, const QImage &picture);
    static inline Calls *calls_ = nullptr;
    QImage picture_;
    bool local_ = false;
    qreal radius_ = 0;
};
