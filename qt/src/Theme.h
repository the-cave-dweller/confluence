// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QColor>
#include <QFileSystemWatcher>
#include <QJsonObject>
#include <QObject>
#include <QVariantList>

// `Theme` in QML: the look the user chose, kept in the file the GTK interface
// uses too, over the colours of the desktop.
class Theme : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool dark MEMBER dark_ NOTIFY changed)
    Q_PROPERTY(QColor window MEMBER window_ NOTIFY changed)
    Q_PROPERTY(QColor card MEMBER card_ NOTIFY changed)
    Q_PROPERTY(QColor text MEMBER text_ NOTIFY changed)
    Q_PROPERTY(QColor dim MEMBER dim_ NOTIFY changed)
    Q_PROPERTY(QColor line MEMBER line_ NOTIFY changed)
    Q_PROPERTY(QColor hover MEMBER hover_ NOTIFY changed)
    Q_PROPERTY(QColor press MEMBER press_ NOTIFY changed)
    Q_PROPERTY(QColor accent MEMBER accent_ NOTIFY changed)
    Q_PROPERTY(QColor onAccent MEMBER onAccent_ NOTIFY changed)
    // The accent as text: lighter on dark, darker on light.
    Q_PROPERTY(QColor accentText MEMBER accentText_ NOTIFY changed)
    Q_PROPERTY(QColor mine MEMBER mine_ NOTIFY changed)
    Q_PROPERTY(QColor onMine MEMBER onMine_ NOTIFY changed)
    Q_PROPERTY(QColor theirs MEMBER theirs_ NOTIFY changed)
    Q_PROPERTY(QColor onTheirs MEMBER onTheirs_ NOTIFY changed)
    Q_PROPERTY(QColor background MEMBER background_ NOTIFY changed)
    // The accent as text inside a bubble of the user's own, inside one of the
    // others', and straight on the background, where stickers stand.
    Q_PROPERTY(QColor mineAccent MEMBER mineAccent_ NOTIFY changed)
    Q_PROPERTY(QColor theirsAccent MEMBER theirsAccent_ NOTIFY changed)
    Q_PROPERTY(QColor backgroundAccent MEMBER backgroundAccent_ NOTIFY changed)
    // What is written straight on the background.
    Q_PROPERTY(QColor onBackground MEMBER onBackground_ NOTIFY changed)
    // Under the lines that stand on it: the days, and what happened in a chat.
    Q_PROPERTY(QColor plate MEMBER plate_ NOTIFY changed)
    Q_PROPERTY(QColor onPlate MEMBER onPlate_ NOTIFY changed)
    Q_PROPERTY(QColor error MEMBER error_ NOTIFY changed)
    Q_PROPERTY(QColor success MEMBER success_ NOTIFY changed)
    Q_PROPERTY(QColor warning MEMBER warning_ NOTIFY changed)
    Q_PROPERTY(QString wallpaper READ wallpaper NOTIFY changed)
    // Factor of the text of messages.
    Q_PROPERTY(qreal messageScale READ messageScale NOTIFY changed)
    Q_PROPERTY(int radius READ radius NOTIFY changed)
    // The corner a bubble has at the side of who speaks.
    Q_PROPERTY(int tail READ tail NOTIFY changed)
    // Whether the network of a chat is a strip of its colour at the side of
    // the row, and not a mark on its picture.
    Q_PROPERTY(bool networkEdge READ networkEdge NOTIFY changed)
    // Whether the rows of the chat list are lower.
    Q_PROPERTY(bool compact READ compact NOTIFY changed)
    // Sizes of text, in pixels, from the font of the desktop.
    Q_PROPERTY(int fontSize MEMBER fontSize_ NOTIFY changed)
    Q_PROPERTY(int small MEMBER small_ NOTIFY changed)
    // How much of its text's colour a quote has over the bubble it is in.
    Q_PROPERTY(qreal quoteTint READ quoteTint CONSTANT)
    // The settings themselves, by the names of the file; unset ones are
    // missing.
    Q_PROPERTY(QVariantMap look READ look NOTIFY changed)
    // [{name, title, accent}]
    Q_PROPERTY(QVariantList presets READ presets CONSTANT)

public:
    explicit Theme(QObject *parent = nullptr);

    QString wallpaper() const { return look_["wallpaper"].toString(); }
    qreal messageScale() const;
    int radius() const;
    int tail() const { return look_["radius"].isDouble() ? radius() : 4; }
    bool networkEdge() const { return look_["network_mark"].toString() == QLatin1String("edge"); }
    // Off for anything that is no answer to it.
    bool compact() const { return look_["compact"].toBool(); }
    static constexpr qreal quoteTint() { return 0.07; }
    QVariantMap look() const;
    QVariantList presets() const;

    // Changes a setting and saves; `undefined` or null goes back to the
    // default.
    Q_INVOKABLE void set(const QString &key, const QVariant &value);
    Q_INVOKABLE void applyPreset(const QString &name);

    // The contrast of two solid colours, 1 to 21, as the guidelines for
    // readable text measure it.
    static qreal contrast(const QColor &a, const QColor &b);
    // `color`, as little changed as possible, so that it reads as text on
    // `on`: taken towards white on a dark ground, towards black on a light one.
    Q_INVOKABLE static QColor readable(const QColor &color, const QColor &on);
    // One of the colours for the names of people, see `senders::colorOf`, as it
    // reads on the ground of a bubble, or in a quote on that.
    Q_INVOKABLE static QColor senderColor(int which, const QColor &ground, bool quoted = false);

Q_SIGNALS:
    void changed();

protected:
    bool eventFilter(QObject *object, QEvent *event) override;

private:
    void load();
    void save();
    void apply();

    QFileSystemWatcher watcher_;
    QJsonObject look_;
    bool dark_ = false, applying_ = false;
    QColor window_, card_, text_, dim_, line_, hover_, press_, accent_, onAccent_, accentText_, mine_, onMine_, theirs_, onTheirs_, mineAccent_, theirsAccent_, backgroundAccent_, background_, onBackground_, plate_, onPlate_, error_, success_, warning_;
    int fontSize_ = 15, small_ = 13;
};
