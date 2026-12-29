// SPDX-License-Identifier: MIT
#pragma once
#include <QLocalSocket>
#include <QQuickPaintedItem>
#include <QImage>
#include <QVariantList>

// The only connection carrying Android frames. No network, files or account
// data in the viewer.
class OfficialView : public QQuickPaintedItem {
    Q_OBJECT
    Q_PROPERTY(QVariantList controls READ controls NOTIFY stateChanged)
    Q_PROPERTY(bool ready READ ready NOTIFY stateChanged)
    Q_PROPERTY(bool editable READ editable NOTIFY stateChanged)
    Q_PROPERTY(bool failed READ failed NOTIFY stateChanged)
public:
    explicit OfficialView(QQuickItem *parent = nullptr);
    QVariantList controls() const { return controls_; }
    bool ready() const { return !image_.isNull() || !controls_.isEmpty(); }
    Q_INVOKABLE void activate(int index, int choice = -1);
    bool failed() const { return failed_; }
    Q_INVOKABLE void start(const QString &action, const QString &file = {});
    Q_INVOKABLE void stop();
    Q_INVOKABLE void input(const QString &op, const QString &text = {});
    Q_INVOKABLE void pointer(const QString &op, double x, double y);
    bool editable() const { return !image_.isNull() && (editor_ == -1 || (editor_ > 0 && editor_ < 8)); }
    Q_INVOKABLE void keyboard();
    void paint(QPainter *painter) override;
    QVariant inputMethodQuery(Qt::InputMethodQuery query) const override;
protected:
    void inputMethodEvent(QInputMethodEvent *event) override;
    void keyPressEvent(QKeyEvent *event) override;
Q_SIGNALS:
    void stateChanged();
    void packResult(bool added);
    void permission(bool granted, bool hidden);
private:
    void read();
    void finish(bool failure);
    QRectF target() const;
    QLocalSocket socket_;
    QImage image_;
    QVariantList controls_;
    qint64 revision_ = 0;
    QSize next_;
    void setEditor(int kind, qint64 tap);
    int editor_ = 0, nextEditor_ = 0;
    qint64 tap_ = 0, nextTap_ = 0;
    bool failed_ = false, held_ = false, control_ = false, running_ = false;
};
