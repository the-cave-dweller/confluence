// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QColor>
#include <QList>
#include <QQuickPaintedItem>
#include <QVariantList>

// How far something is that plays: the bars of a voice message, or a line with
// a knob for everything else. What was not played yet is fainter.
class SeekLine : public QQuickPaintedItem
{
    Q_OBJECT
    // Loudness along the length, 0 to 100. Without any, the bars are made from
    // `seed`, the id of the message.
    Q_PROPERTY(QVariantList samples MEMBER samples_ NOTIFY repaint)
    Q_PROPERTY(QString seed MEMBER seed_ NOTIFY repaint)
    // What is recorded right now: the last of the samples with a bar each, all of
    // them in the whole colour. New ones come in at the right.
    Q_PROPERTY(bool live MEMBER live_ NOTIFY repaint)
    // How many steps the last of those have still to go: a new one comes in from
    // the right, growing, while those before it move over.
    Q_PROPERTY(qreal lag MEMBER lag_ NOTIFY repaint)
    // A line instead of bars, and whether it has its knob.
    Q_PROPERTY(bool plain MEMBER plain_ NOTIFY repaint)
    Q_PROPERTY(bool knob MEMBER knob_ NOTIFY repaint)
    // How much of its growth the knob has, from 0 to 1. Under a finger it is
    // larger.
    Q_PROPERTY(qreal swell MEMBER swell_ NOTIFY repaint)
    // 0 to 1.
    Q_PROPERTY(qreal progress MEMBER progress_ NOTIFY repaint)
    Q_PROPERTY(QColor color MEMBER color_ NOTIFY repaint)

public:
    // The middle of the knob goes from end to end of the line, which is shorter
    // at each by what the knob needs when it is held.
    static constexpr qreal KNOB = 6, HELD = 1.3, INSET = KNOB * HELD;

    explicit SeekLine(QQuickItem *parent = nullptr);
    void paint(QPainter *painter) override;

    // The part of the length that lies at a place across the item.
    Q_INVOKABLE qreal partAt(qreal x) const;

    // How many bars go in a width.
    static int barCount(qreal width);
    // Reduces samples to `count` bars, each as high as the loudest it covers.
    static QList<int> bars(const QList<int> &samples, int count);
    // The last of them, as many as fit.
    static QList<int> latest(const QList<int> &samples, int count);
    // Stands in for the bars of a message that came without them: gentle hills
    // that are always the same for the same message.
    static QList<int> pattern(const QString &id);
    // How much of a bar was played, 0 to 1.
    static qreal played(int bar, int count, qreal progress);

Q_SIGNALS:
    void repaint();

private:
    void paintBars(QPainter *painter) const;
    void paintLive(QPainter *painter, const QList<int> &samples) const;
    // One with its left edge at `x`, and so much of it.
    void paintBar(QPainter *painter, qreal x, int loud, qreal alpha, qreal grown = 1) const;
    void paintLine(QPainter *painter) const;
    QColor shade(qreal alpha) const;

    QVariantList samples_;
    QString seed_;
    QColor color_;
    qreal progress_ = 0, lag_ = 0, swell_ = 0;
    bool plain_ = false, knob_ = false, live_ = false;
};
