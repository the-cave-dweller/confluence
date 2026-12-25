// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Media.h"

#include "Pictures.h"
#include "Tests.h"
#include "Texts.h"

#include <QImage>
#include <QTemporaryDir>

// What is shown of a message's media.
class MediaTest : public QObject
{
    Q_OBJECT
    static QJsonObject transfer(const char *state, bool upload = false)
    {
        return {{"account", "a"}, {"chat", "c"}, {"message", "m"}, {"upload", upload}, {"state", state}, {"done", 45}, {"total", 100}};
    }
    static QJsonObject content(const char *path, const char *state) { return {{"path", path ? QJsonValue(path) : QJsonValue()}, {"state", state}}; }
    static QString shown(const QJsonObject &transfer, const QJsonObject &content, bool exists) { return media::stateOf(transfer, content, exists).name(); }
    // A number as the interface writes it.
    static QString said(QString text) { return text.replace('.', decimalMark()); }

private Q_SLOTS:
    void whatIsShownFollowsTheFileThenTheTransferThenTheMessage()
    {
        const QJsonObject remote = content(nullptr, "remote"), here = content("/x", "remote");
        // The file is there, whatever its message said before.
        QCOMPARE(shown({}, here, true), "here");
        QCOMPARE(shown({}, content("/x", "failed"), true), "here");
        // What comes then is a better copy of it.
        QCOMPARE(shown(transfer("waiting"), here, true), "here");
        QCOMPARE(shown(transfer("running"), here, true), "here");
        // A transfer wins over the rest, a path to nothing included.
        for (const QJsonObject &one : {remote, here, content(nullptr, "gone"), content(nullptr, "failed")}) {
            QCOMPARE(shown(transfer("waiting"), one, false), "waiting");
            QCOMPARE(shown(transfer("running"), one, false), "downloading");
        }
        QCOMPARE(shown({}, content(nullptr, "gone"), false), "gone");
        QCOMPARE(shown({}, content(nullptr, "failed"), false), "failed");
        // Never asked for, stopped by the user, or cleaned away.
        QCOMPARE(shown({}, remote, false), "remote");
        QCOMPARE(shown({}, content(nullptr, "declined"), false), "remote");
        QCOMPARE(shown({}, here, false), "remote");
        // An older daemon says nothing of it.
        QCOMPARE(shown({}, {}, false), "remote");
    }

    void aTransferThatIsOverOrGoesUpSaysNothingAboutTheFile()
    {
        for (const char *state : {"done", "failed", "gone", "cancelled"})
            QCOMPARE(shown(transfer(state), content("/x", "remote"), true), "here");
        QCOMPARE(shown(transfer("running", true), content("/x", "remote"), true), "here");
        QCOMPARE(shown(transfer("waiting", true), content(nullptr, "remote"), false), "remote");
    }

    void percentIsClamped()
    {
        const auto percent = [](qint64 done, qint64 total) { return media::State{media::View::Downloading, done, total}.percent(); };
        QCOMPARE(percent(0, 200), 0);
        QCOMPARE(percent(90, 200), 45);
        QCOMPARE(percent(29, 100), 29);
        QCOMPARE(percent(300, 200), 100);
        QCOMPARE(percent(std::numeric_limits<qint64>::max(), std::numeric_limits<qint64>::max()), 100);
        QCOMPARE(percent(5, 0), -1);
        QCOMPARE(percent(5, -1), -1);
        QCOMPARE((media::State{media::View::Waiting, 1, 4}.percent()), -1);
    }

    void sizeTextRounds()
    {
        QCOMPARE(media::sizeText(0), "");
        QCOMPARE(media::sizeText(-1), "");
        QCOMPARE(media::sizeText(999), "999 B");
        QCOMPARE(media::sizeText(18'400), "18 kB");
        QCOMPARE(media::sizeText(999'499), "999 kB");
        QCOMPARE(media::sizeText(999'500), "1 MB");
        QCOMPARE(media::sizeText(1'249'000), said("1.2 MB"));
        QCOMPARE(media::sizeText(12'000'000), "12 MB");
        QCOMPARE(media::sizeText(62'914'560), said("62.9 MB"));
        QCOMPARE(media::sizeText(999'960'000), "1 GB");
        QCOMPARE(media::sizeText(2'500'000'000), said("2.5 GB"));
        QCOMPARE(media::sizeText(1'500'000'000'000), said("1.5 TB"));
    }

    void pictureBoxKeepsAspectWithinLimits()
    {
        // A usual photo, lying and standing, on a phone and on a desktop.
        QCOMPARE(media::box({1280, 960}, false), QSize(300, 225));
        QCOMPARE(media::box({1280, 960}, true), QSize(320, 240));
        QCOMPARE(media::box({960, 1280}, false), QSize(255, 340));
        QCOMPARE(media::box({960, 1280}, true), QSize(300, 400));
        // A small one is as wide as the least.
        QCOMPARE(media::box({120, 120}, false), QSize(240, 240));
        QCOMPARE(media::box({280, 140}, false), QSize(280, 140));
        // Too long either way: cropped at the limits.
        QCOMPARE(media::box({1000, 4000}, false), QSize(240, 340));
        QCOMPARE(media::box({1000, 4000}, true), QSize(240, 400));
        QCOMPARE(media::box({4000, 400}, true), QSize(320, 96));
        // Nobody knows the size.
        QCOMPARE(media::box({}, false), QSize(240, 180));
        QCOMPARE(media::box({100, 0}, true), QSize(240, 180));
    }

    void fileTileIconByMime()
    {
        QCOMPARE(media::fileIcon("application/pdf"), "file");
        QCOMPARE(media::fileIcon("application/vnd.oasis.opendocument.text"), "file");
        QCOMPARE(media::fileIcon("application/zip"), "package");
        QCOMPARE(media::fileIcon("application/vnd.debian.binary-package"), "package");
        QCOMPARE(media::fileIcon("text/plain"), "text");
        QCOMPARE(media::fileIcon("application/json"), "text");
        QCOMPARE(media::fileIcon("audio/ogg; codecs=opus"), "music");
        QCOMPARE(media::fileIcon("video/mp4"), "film");
        QCOMPARE(media::fileIcon("image/heic"), "pictures");
        QCOMPARE(media::fileIcon(""), "file");
        // In a few letters, from its name or else its type.
        QCOMPARE(media::typeName("Report.pdf", "application/octet-stream"), "PDF");
        QCOMPARE(media::typeName("archive.tar.gz", ""), "GZ");
        QCOMPARE(media::typeName("a note. And more", "text/plain"), "PLAIN");
        QCOMPARE(media::typeName(".hidden", "application/x-shellscript"), "SHELLSCRIPT");
        QCOMPARE(media::typeName("", "application/octet-stream"), "");
    }

    void whatIsSaidOfAFile()
    {
        const QJsonObject file{{"file_name", "Report.pdf"}, {"mime", "application/pdf"}, {"size", 1'249'000}};
        const auto line = [&file](media::View view, qint64 done = 0, qint64 total = -1) { return media::fileLine({view, done, total}, file); };
        QCOMPARE(line(media::View::Here), said("PDF · 1.2 MB"));
        QCOMPARE(line(media::View::NotHere), said("PDF · 1.2 MB"));
        QCOMPARE(line(media::View::Waiting), text("Downloading…"));
        QCOMPARE(line(media::View::Downloading, 5), text("Downloading…"));
        QCOMPARE(line(media::View::Downloading, 562'050, 1'249'000), textWith2("{} of {}", "45 %", said("1.2 MB")));
        QCOMPARE(line(media::View::Failed), text("Could not download"));
        QCOMPARE(line(media::View::Gone), text("No longer on the server"));
        QCOMPARE(media::note({media::View::Here}, file), "");
        QCOMPARE(media::note({media::View::NotHere}, file), said("1.2 MB"));
        QCOMPARE(media::note({media::View::Waiting}, file), "");
        QCOMPARE(media::note({media::View::NotHere}, {}), "");
    }

    // Whatever its shape, a cover is as large as asked for.
    void captionForEachState()
    {
        using media::View;
        const QJsonObject note{{"kind", "voice"}, {"duration_ms", 7000}, {"size", 18'000}};
        const auto says = [&note](View view, qint64 done = 0, qint64 total = 0) { return media::caption({view, done, total}, note); };
        QCOMPARE(says(View::Here), "0:07");
        QCOMPARE(says(View::NotHere), "0:07 · 18 kB");
        QCOMPARE(says(View::Waiting), text("Downloading…"));
        QCOMPARE(says(View::Downloading, 1), text("Downloading…"));
        QCOMPARE(says(View::Downloading, 45, 100), text("Downloading…") + " 45 %");
        QCOMPARE(says(View::Failed), text("Could not download"));
        QCOMPARE(says(View::Gone), text("No longer on the server"));
        // Of one that does not say how long it is, the size at least.
        const QJsonObject bare{{"kind", "voice"}, {"size", 18'000}};
        QCOMPARE(media::caption({View::Here}, bare), "18 kB");
        QCOMPARE(media::caption({View::NotHere}, bare), "18 kB");
        QCOMPARE(media::caption({View::Here}, {{"kind", "voice"}}), "");
        QCOMPARE(media::clock(3'725'000), "62:05");
    }

    void aCoverFillsItsPlace()
    {
        const QTemporaryDir folder;
        QImage picture(100, 50, QImage::Format_RGB32);
        picture.fill(Qt::red);
        const QString path = folder.filePath("p.png");
        QVERIFY(picture.save(path));
        PictureProvider provider;
        const auto drawn = [&](const QString &address) {
            QSize size;
            return provider.requestImage(QString(address).remove("image://picture/"), &size, {40, 60});
        };
        QCOMPARE(drawn(pictures::coverAddress(path, {})).size(), QSize(40, 60));
        const QImage rounded = drawn(pictures::coverAddress(path, {10, 10, 10, 10}));
        QCOMPARE(rounded.size(), QSize(40, 60));
        QCOMPARE(qAlpha(rounded.pixel(0, 0)), 0);
        QCOMPARE(QColor(rounded.pixel(20, 30)), QColor(Qt::red));
        // Each corner has its own.
        const QImage part = drawn(pictures::coverAddress(path, {0, 10, 10, 0}));
        QCOMPARE(QColor(part.pixel(0, 0)), QColor(Qt::red));
        QCOMPARE(qAlpha(part.pixel(39, 0)), 0);
        QCOMPARE(qAlpha(part.pixel(0, 59)), 0);
        QCOMPARE(QColor(part.pixel(39, 59)), QColor(Qt::red));
        const QImage little = drawn(pictures::coverAddress(path, {0, 3, 0, 14}));
        QVERIFY(qAlpha(little.pixel(39, 0)) < 20);
        QCOMPARE(QColor(little.pixel(36, 2)), QColor(Qt::red));
        QCOMPARE(qAlpha(little.pixel(37, 57)), 0);
        // One that is too large for it ends in the middle.
        QCOMPARE(QColor(drawn(pictures::coverAddress(path, {90, 90, 90, 90})).pixel(20, 30)), QColor(Qt::red));
        QCOMPARE(drawn(pictures::address(path, 0)).size(), QSize(40, 20));
        QCOMPARE(pictures::coverAddress({}, {3, 3, 3, 3}), "");
    }
};

CONFLUENCE_TEST(MediaTest, "media")
#include "media.moc"
