// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QElapsedTimer>
#include <QJsonObject>
#include <QObject>
#include <QProcess>
#include <QTimer>
#include <memory>

class QMediaPlayer;

// `Recorder` in QML: a voice message being recorded, to Opus in Ogg. The same
// GStreamer pipeline as the GTK interface, run by gst-launch-1.0, whose output
// carries the samples the level and the waveform are measured on.
class Recorder : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool active READ active NOTIFY activeChanged)
    Q_PROPERTY(int level READ level NOTIFY ticked)
    Q_PROPERTY(qint64 elapsed READ elapsed NOTIFY ticked)

public:
    explicit Recorder(QObject *parent = nullptr);
    ~Recorder() override;
    bool active() const { return process_ && !finishing_; }
    int level() const { return levels_.isEmpty() ? 0 : levels_.last(); }
    qint64 elapsed() const { return active() ? clock_.elapsed() : 0; }

    Q_INVOKABLE void start();
    // The finished message comes in `recorded`.
    Q_INVOKABLE void finish();
    Q_INVOKABLE void cancel();

Q_SIGNALS:
    void activeChanged();
    void ticked();
    void recorded(const QJsonObject &media);
    void failed();

private:
    void measure();
    void drop(bool keepFile);

    QProcess *process_ = nullptr;
    QString path_;
    QByteArray samples_;
    QList<int> levels_;
    QElapsedTimer clock_;
    QTimer tick_;
    qint64 length_ = 0;
    bool finishing_ = false;
};

// `Player` in QML: one for the whole program, so starting a file stops the
// one before. With CONFLUENCE_AUDIO_SINK in the environment, which tests set,
// it opens no sound device: Qt cannot play into the GStreamer element the
// variable names, so it plays at the same pace into nothing.
class Player : public QObject
{
    Q_OBJECT
    Q_PROPERTY(QString path READ path NOTIFY changed)
    Q_PROPERTY(bool playing READ playing NOTIFY changed)
    Q_PROPERTY(qint64 position READ position NOTIFY positionChanged)
    Q_PROPERTY(qint64 length READ length NOTIFY changed)

public:
    explicit Player(QObject *parent = nullptr);
    ~Player() override;
    QString path() const { return path_; }
    bool playing() const;
    qint64 position() const;
    qint64 length() const;

    Q_INVOKABLE void toggle(const QString &path);
    Q_INVOKABLE void stop();

Q_SIGNALS:
    void changed();
    void positionChanged();
    void failed();

private:
    std::unique_ptr<QMediaPlayer> player_;
    QString path_;
};
