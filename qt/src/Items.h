// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "QrCode.h"

#include <QImage>
#include <QQuickPaintedItem>
#include <QVariantList>

class Calls;

// The bars of a voice message, the played part in full colour.
class WaveformItem : public QQuickPaintedItem
{
    Q_OBJECT
    Q_PROPERTY(QVariantList samples MEMBER samples_ NOTIFY repaint)
    Q_PROPERTY(qreal progress MEMBER progress_ NOTIFY repaint)
    Q_PROPERTY(QColor color MEMBER color_ NOTIFY repaint)
public:
    explicit WaveformItem(QQuickItem *parent = nullptr);
    void paint(QPainter *painter) override;
Q_SIGNALS:
    void repaint();

private:
    QVariantList samples_;
    qreal progress_ = 0;
    QColor color_;
};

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
public:
    explicit VideoItem(QQuickItem *parent = nullptr);
    static void setCalls(Calls *calls) { calls_ = calls; }
    void paint(QPainter *painter) override;
Q_SIGNALS:
    void localChanged();

private:
    void take(bool local, const QImage &picture);
    static inline Calls *calls_ = nullptr;
    QImage picture_;
    bool local_ = false;
};
