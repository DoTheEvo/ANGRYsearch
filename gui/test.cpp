// Drives the real window on a made-up tree. Needs angrysearch-update, which is
// built next to this program.
#include "icons.h"
#include "look.h"
#include "results.h"
#include "settings.h"
#include "window.h"

#include <QButtonGroup>
#include <QCheckBox>
#include <QClipboard>
#include <QComboBox>
#include <QElapsedTimer>
#include <QFontDatabase>
#include <QHeaderView>
#include <QLabel>
#include <QLineEdit>
#include <QMessageBox>
#include <QMimeData>
#include <QPlainTextEdit>
#include <QProcess>
#include <QPushButton>
#include <QRegularExpression>
#include <QSpinBox>
#include <QTemporaryDir>
#include <QTest>
#include <QToolButton>

class WindowTest : public QObject {
    Q_OBJECT

    QTemporaryDir dir;
    QString root;

    void write(const QString &name, const QByteArray &content) {
        QFile file(root + '/' + name);
        QVERIFY(file.open(QIODevice::WriteOnly));
        file.write(content);
    }

    void script(const QString &name, const QByteArray &text) {
        QFile file(dir.path() + "/bin/" + name);
        QVERIFY(file.open(QIODevice::WriteOnly));
        file.write("#!/bin/sh\n" + text);
        file.setPermissions(QFile::ReadOwner | QFile::WriteOwner | QFile::ExeOwner);
    }

    QByteArray opened() {
        QFile file(dir.path() + "/opened");
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray();
    }

    static QStringList names(const Window &w) {
        QStringList out;
        for (int row = 0; row < w.model->rowCount(); ++row)
            out << w.model->index(row, 0).data().toString();
        return out;
    }

    static QStringList localFiles(const QMimeData *mime) {
        QStringList out;
        for (const QUrl &url : mime->urls())
            out << url.toLocalFile();
        return out;
    }

    static void clickHeader(Window &w, int column) {
        QHeaderView *h = w.table->horizontalHeader();
        const QPoint at(h->sectionViewportPosition(column) + 20, h->height() / 2);
        QTest::mouseClick(h->viewport(), Qt::LeftButton, {}, at);
    }

private slots:
    void initTestCase() {
        QVERIFY(dir.isValid());
        root = dir.path() + "/root";
        for (const char *d : {"root/films", "bin", "config/angrysearch"})
            QVERIFY(QDir(dir.path()).mkpath(d));
        write("films/small.mkv", "1");
        write("films/big.mkv", QByteArray(5000, 'x'));
        write("films/mid.mkv", QByteArray(300, 'x'));
        write(QString::fromUtf8("films/P\u0159\u00edli\u0161, 100%.txt"), "12");
        const QDateTime now = QDateTime::currentDateTime();
        const std::pair<const char *, QDateTime> ages[] = {{"films/mid.mkv", now.addDays(-1)},
                                                           {"films/small.mkv", now.addYears(-3)}};
        for (const auto &[name, time] : ages) {
            QFile file(root + '/' + name);
            QVERIFY(file.open(QIODevice::ReadWrite) && file.setFileTime(time, QFile::FileModificationTime));
        }
        QFile config(dir.path() + "/config/angrysearch/angrysearch.toml");
        QVERIFY(config.open(QIODevice::WriteOnly));
        config.write("[index]\nroot = \"" + root.toUtf8() + "\"\n");
        config.close();
        // Nothing may really open.
        const QByteArray log = "echo \"$1\" >> '" + dir.path().toUtf8() + "/opened'\n";
        // Lasts as long as the "program", as it does without a desktop.
        script("xdg-open", log + "[ ! -e '" + dir.path().toUtf8() + "/broken-opener' ] || exit 3\nsleep 1\n");
        script("dbus-send", "exit 1\n");
        // The real timer must stay as it is.
        script("systemctl", QByteArray("cd '") + dir.path().toUtf8() + R"('
# About automounts of this computer that are asleep.
[ "$1" != show ] || exit 1
if [ "$2" = show ]; then
    if [ -e on ]; then state="ActiveState=active UnitFileState=enabled NextElapseUSecRealtime=@4000000000"
    else state="ActiveState=inactive UnitFileState=disabled"; fi
    printf '%s\n' LoadState=loaded $state "" LoadState=loaded ActiveState=inactive Result=success \
        ExecMainExitTimestamp=@1700000000
    exit
fi
[ "$2" != is-enabled ] || { [ -e on ]; exit; }
echo "$*" >> timer
[ ! -e refuse ] || { echo refused >&2; exit 1; }
case "$2" in enable) touch on;; disable) rm -f on;; esac
)");
        script("loginctl", QByteArray("cd '") + dir.path().toUtf8() + R"('
case "$1" in show-user) [ ! -e lingers ] || echo Linger=yes;; enable-linger) touch lingers;; esac
)");
        qputenv("PATH", (dir.path() + "/bin:").toUtf8() + qgetenv("PATH"));
        // An open window of the user's must not notice.
        QVERIFY(QDir(dir.path()).mkpath("run"));
        QFile::setPermissions(dir.path() + "/run", QFile::ReadOwner | QFile::WriteOwner | QFile::ExeOwner);
        qputenv("XDG_RUNTIME_DIR", (dir.path() + "/run").toUtf8());
        for (const char *kind : {"CONFIG", "CACHE", "STATE"})
            qputenv(QByteArray("XDG_") + kind + "_HOME",
                    (dir.path() + '/' + QString::fromLatin1(kind).toLower()).toUtf8());
    }

    // The first start makes the index by itself.
    void searchesAndSorts() {
        Window w;
        QVERIFY2(w.error.isEmpty(), qPrintable(w.error));
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        QTest::keyClicks(w.input, "FILMS mkv");
        QTRY_COMPARE(names(w), QStringList({"big.mkv", "mid.mkv", "small.mkv"}));
        QCOMPARE(w.model->index(0, 1).data().toString(), root + "/films");
        QTRY_COMPARE(w.model->index(0, 2).data().toString(), QString("4.9 KiB"));
        const QModelIndex date = w.model->index(0, ResultsModel::Date);
        QVERIFY2(date.data().toString().startsWith("Today "), qPrintable(date.data().toString()));
        QVERIFY(date.data(Qt::ToolTipRole).toString().startsWith(QDate::currentDate().toString(Qt::ISODate)));
        QCOMPARE(w.status->text(), QString("3"));
        QCOMPARE(w.age->text(), QString("indexed just now"));
        w.input->setText("films mkv //");
        QTRY_COMPARE(w.status->text(), QString("0"));
        w.input->setText("films /");
        QTRY_COMPARE(w.status->text(), QString("1"));
        w.input->setText("FILMS mkv");
        QTRY_COMPARE(names(w), QStringList({"big.mkv", "mid.mkv", "small.mkv"}));

        w.input->setText("films");
        QTRY_COMPARE(names(w).value(0), QString("films"));
        clickHeader(w, ResultsModel::Size);
        QTRY_COMPARE(names(w).value(0), QString("big.mkv"));
        QCOMPARE(names(w).last(), QString("films"));
        QCOMPARE(w.table->horizontalHeader()->sortIndicatorSection(), int(ResultsModel::Size));
        QCOMPARE(w.model->entry(0)->share, 1.0f);
        QCOMPARE(w.model->entry(1)->share, 0.06f);
        QCOMPARE(w.model->entry(w.model->rowCount() - 1)->share, 0.0f);
        const QString shot = qEnvironmentVariable("ANGRY_SCREENSHOT");
        if (!shot.isEmpty()) {
            w.table->selectRow(1);
            QTest::qWait(100);
            QVERIFY(w.grab().save(shot + ".png"));
        }
        w.close();
    }

    // It is up to the user to turn them on.
    void tellsThatHourlyUpdatesAreOff() {
        QFile on(dir.path() + "/on");
        const auto told = [](const Window &w) { return w.notice->isVisible(); };
        {
            Window w;
            w.show();
            QTRY_VERIFY(told(w));
            QCOMPARE(w.notice->text(), QString("hourly updates are off, F12 to turn on"));
            QTRY_VERIFY(w.age->isVisible() && !w.status->text().isEmpty());
            const QString shot = qEnvironmentVariable("ANGRY_SCREENSHOT");
            if (!shot.isEmpty())
                QVERIFY(w.grab().save(shot + ".notice.png"));
            const int end = w.age->mapTo(&w, QPoint(w.age->width(), 0)).x();
            QVERIFY(w.notice->x() < w.age->x());
            QVERIFY2(end > w.width() - 20, qPrintable(QString::number(end)));
            // Only for a moment, and the rest stays.
            QTRY_VERIFY(!told(w));
            QVERIFY(w.age->isVisible() && !w.status->text().isEmpty());
            QVERIFY(!on.exists() && !QFile::exists(dir.path() + "/timer"));
            QVERIFY(!QFile::exists(dir.path() + "/lingers"));
            w.openSettings();
            auto *s = w.findChild<Settings *>();
            QTRY_VERIFY(s->hourly->isEnabled());
            QCOMPARE(s->hourly->text(), QString("Turn on"));
            s->hourly->click();
            QTRY_VERIFY(on.exists());
            QVERIFY(QFile::exists(dir.path() + "/lingers"));
        }
        // Nothing to tell.
        Window w;
        w.show();
        w.openSettings();
        QTRY_COMPARE(w.findChild<Settings *>()->hourly->text(), QString("Turn off"));
        QVERIFY(!told(w));
    }

    void remembersTheOrder() {
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        w.input->setText("films");
        QTRY_COMPARE(names(w).value(0), QString("big.mkv"));
        clickHeader(w, ResultsModel::Path);
        QTRY_COMPARE(names(w).value(0), QString("films"));
        w.close();
    }

    void sortsByKey() {
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        w.input->setText("films mkv");
        const auto *header = w.table->horizontalHeader();
        // As a click does, from the search box and from the results.
        for (int column = 0; column < ResultsModel::ColumnCount; ++column) {
            w.input->setFocus();
            QTest::keyClick(w.input, Qt::Key(Qt::Key_F1 + column));
            QCOMPARE(header->sortIndicatorSection(), column);
            const Qt::SortOrder first = header->sortIndicatorOrder();
            w.table->setFocus();
            QTest::keyClick(w.table, Qt::Key(Qt::Key_F1 + column));
            QCOMPARE(header->sortIndicatorSection(), column);
            QVERIFY(header->sortIndicatorOrder() != first);
        }
        QTest::keyClick(&w, Qt::Key_F3);
        QTRY_COMPARE(names(w), QStringList({"big.mkv", "mid.mkv", "small.mkv"}));
        QTest::keyClick(&w, Qt::Key_F3);
        QTRY_COMPARE(names(w), QStringList({"small.mkv", "mid.mkv", "big.mkv"}));
        QCOMPARE(w.model->headerData(2, Qt::Horizontal, Qt::ToolTipRole).toString(), QString("Sort (F3)"));
    }

    void filtersByKind() {
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        const int all = w.model->rowCount();
        w.input->setFocus();
        QTest::mouseClick(w.filters->button(2), Qt::LeftButton);
        QTRY_COMPARE(names(w), QStringList({"big.mkv", "mid.mkv", "small.mkv"}));
        QVERIFY(w.input->hasFocus());
        // Stays while typing, sorting and updating.
        w.input->setText("films mid");
        QTRY_COMPARE(names(w), QStringList({"mid.mkv"}));
        w.input->setText("films");
        QTRY_COMPARE(w.model->rowCount(), 3);
        w.updateButton->click();
        const auto lit = [&w] { return w.age->property("lit").toBool(); };
        QVERIFY(!lit() && !w.age->isVisible());
        QTRY_VERIFY(w.updateButton->isEnabled());
        QTRY_VERIFY(lit());
        QCOMPARE(w.age->text(), QString("indexed just now"));
        QCOMPARE(w.status->text(), QString("3"));
        QVERIFY(!w.outcome->isVisible());
        // Only the color changes.
        const QRect place = w.age->geometry();
        QTRY_VERIFY_WITH_TIMEOUT(!lit(), 4500);
        QCOMPARE(w.age->geometry(), place);
        QTest::qWait(300);
        QCOMPARE(w.model->rowCount(), 3);
        QTest::keyClick(&w, Qt::Key_2, Qt::ControlModifier);
        QTRY_COMPARE(names(w), QStringList({"films"}));
        QVERIFY(w.filters->button(1)->isChecked() && !w.filters->button(2)->isChecked());
        QTest::keyClick(&w, Qt::Key_6, Qt::ControlModifier);
        QTRY_COMPARE(w.model->rowCount(), 1);
        QTRY_VERIFY(names(w).value(0).endsWith("100%.txt"));
        QTest::keyClick(&w, Qt::Key_1, Qt::ControlModifier);

        // One further, and round the ends.
        QTest::keyClick(w.input, Qt::Key_Right, Qt::AltModifier);
        QCOMPARE(w.filters->checkedId(), 1);
        QTRY_COMPARE(names(w), QStringList({"films"}));
        QTest::keyClick(w.input, Qt::Key_Left, Qt::AltModifier);
        QTest::keyClick(w.input, Qt::Key_Left, Qt::AltModifier);
        QCOMPARE(w.filters->checkedId(), 5);
        w.table->setFocus();
        QTest::keyClick(w.table, Qt::Key_Right, Qt::AltModifier);
        QCOMPARE(w.filters->checkedId(), 0);
        QVERIFY(w.table->hasFocus());
        // Without Alt they move the cursor.
        w.input->setFocus();
        w.input->setCursorPosition(3);
        QTest::keyClick(w.input, Qt::Key_Left);
        QCOMPARE(w.input->cursorPosition(), 2);
        QCOMPARE(w.filters->checkedId(), 0);
        w.input->setText("films mkv");
        for (const auto &[key, mods, at] : {std::tuple(Qt::Key_Home, Qt::NoModifier, 0),
                                            std::tuple(Qt::Key_Right, Qt::ControlModifier, 6),
                                            std::tuple(Qt::Key_End, Qt::NoModifier, 9),
                                            std::tuple(Qt::Key_Left, Qt::ControlModifier, 6)}) {
            QTest::keyClick(w.input, key, mods);
            QCOMPARE(w.input->cursorPosition(), at);
        }
        w.input->clear();
        QTRY_COMPARE(w.model->rowCount(), all);
    }

    void worksByKeyboard() {
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        QTest::keyClicks(w.input, "mkv");
        QTRY_COMPARE(w.model->rowCount(), 3);
        QTest::keyClick(w.input, Qt::Key_Return);
        QCOMPARE(w.table->currentIndex().row(), 0);
        QTest::keyClick(w.table, Qt::Key_Down);
        QTest::keyClick(w.table, Qt::Key_Return);
        QTRY_COMPARE(opened(), (root + "/films/mid.mkv\n").toUtf8());
        QTest::keyClick(w.table, Qt::Key_Return, Qt::ShiftModifier);
        QTRY_COMPARE(opened(), (root + "/films/mid.mkv\n" + root + "/films\n").toUtf8());

        // Tab goes to and fro, on the same entry.
        for (const auto &back : {Qt::NoModifier, Qt::ShiftModifier}) {
            QTest::keyClick(w.table, Qt::Key_Tab, back);
            QVERIFY(w.input->hasFocus());
            QTest::keyClick(w.input, Qt::Key_Tab);
            QVERIFY(w.table->hasFocus());
            QCOMPARE(w.table->currentIndex().row(), 1);
        }

        // Typing in the table goes on in the search box.
        QTest::keyClicks(w.table, "x");
        QCOMPARE(w.input->text(), QString("mkvx"));
        QTRY_COMPARE(w.model->rowCount(), 0);
        QTest::keyClick(w.input, Qt::Key_Tab);
        QVERIFY(w.input->hasFocus());

        w.input->setText("^b.*v$");
        w.switchSearch();
        w.switchSearch();
        QTRY_COMPARE(names(w), QStringList({"big.mkv"}));
        w.input->setText("(");
        QTRY_VERIFY2(w.status->text().contains("unclosed"), qPrintable(w.status->text()));
    }

    void switchesAndRemembersTheSearch() {
        const auto sign = [](Window &w) {
            auto *label = w.findChild<QLabel *>("by");
            const auto *header = w.findChild<ResultsHeader *>();
            QString lit = label->isVisible() ? label->text() : QString();
            for (int column = 0; column < 4; ++column)
                lit += header->searched(column) ? '+' : '-';
            return lit;
        };
        {
            Window w;
            w.show();
            QTRY_VERIFY(w.model->rowCount() > 5);
            QCOMPARE(sign(w), QString("-+--"));
            w.input->setText("films");
            QTRY_VERIFY2(w.status->text().toInt() > 1, qPrintable(w.status->text()));
            QTest::keyClick(w.input, Qt::Key_F8);
            QCOMPARE(sign(w), QString("+---"));
            QTRY_COMPARE(names(w), QStringList({"films"}));
            QCOMPARE(w.status->text(), QString("1"));
            w.close();
        }
        {
            Window w;
            w.show();
            QCOMPARE(sign(w), QString("+---"));
            QTRY_VERIFY(w.model->rowCount() > 5);
            w.input->setText("films");
            QTRY_COMPARE(names(w), QStringList({"films"}));
            QTest::keyClick(w.input, Qt::Key_F8);
            QCOMPARE(sign(w), QString("regex+---"));
            QTest::keyClick(w.input, Qt::Key_F8);
            QCOMPARE(sign(w), QString("-+--"));
            QTRY_VERIFY(w.model->rowCount() > 1);
            w.close();
        }
        Window w;
        w.show();
        QCOMPARE(sign(w), QString("-+--"));
    }

    void copiesAndDrags() {
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        w.input->setText("prilis");
        QTRY_COMPARE(w.model->rowCount(), 1);
        w.table->selectRow(0);
        const QString path = root + QString::fromUtf8("/films/P\u0159\u00edli\u0161, 100%.txt");
        w.copyPath();
        QCOMPARE(QApplication::clipboard()->text(), path);
        w.copyFile();
        QCOMPARE(localFiles(QApplication::clipboard()->mimeData()), QStringList({path}));
        std::unique_ptr<QMimeData> dragged(w.model->mimeData({w.model->index(0, 0)}));
        QCOMPARE(localFiles(dragged.get()), QStringList({path}));
        QCOMPARE(w.model->supportedDragActions(), Qt::CopyAction);
        // A name that is not valid UTF-8 keeps its bytes.
        QCOMPARE(toUrl("/a\xff b").toEncoded(), QByteArray("file:///a%FF%20b"));
    }

    void staysOnTheSelectedEntry() {
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        w.input->setText("mkv");
        QTRY_COMPARE(w.model->rowCount(), 3);
        w.table->selectRow(1);
        write("films/another.mkv", "1");
        w.updateButton->click();
        QTRY_COMPARE_WITH_TIMEOUT(w.model->rowCount(), 4, 8000);
        QCOMPARE(w.table->currentIndex().data().toString(), QString("mid.mkv"));
        QCOMPARE(w.table->currentIndex().row(), 2);
    }

    void changesSettings() {
        const QString file = dir.path() + "/config/angrysearch/angrysearch.toml";
        const auto text = [&] {
            QFile f(file);
            return f.open(QIODevice::ReadOnly) ? f.readAll() : QByteArray();
        };
        QFile edit(file);
        QVERIFY(edit.open(QIODevice::Append));
        edit.write("# my comment\n");
        edit.close();
        const QByteArray before = text();
        const QColor base = QApplication::palette().color(QPalette::Base);
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        w.input->setText("mkv");
        QTRY_VERIFY(w.model->rowCount() >= 3);
        const auto dialog = [&] {
            w.settingsButton->click();
            return w.findChild<Settings *>();
        };

        const auto close = [&](QPointer<Settings> &s) {
            s->reject();
            QTRY_VERIFY(!s);
        };

        // F12 opens and closes it.
        w.activateWindow();
        QVERIFY(QTest::qWaitForWindowActive(&w));
        QTest::keyClick(&w, Qt::Key_F12);
        QPointer<Settings> s = w.findChild<Settings *>();
        QVERIFY(s && s->isVisible());
        QVERIFY(QTest::qWaitForWindowActive(s));
        QTest::keyClick(s, Qt::Key_F12);
        QTRY_VERIFY(!s);
        QVERIFY(!w.findChild<Settings *>());

        // A folder that is not there stays unsaved, and can be taken back.
        s = dialog();
        QCOMPARE(s->root->text(), root);
        QVERIFY(!s->waiting->isVisible());
        s->root->setText("/no/such/folder");
        QVERIFY(s->waiting->isVisible());
        QCOMPARE(text(), before);
        s->apply->click();
        QVERIFY(s->isVisible() && s->waiting->isVisible() && s->problem->text().contains("/no/such/folder"));
        QCOMPARE(text(), before);
        s->undo->click();
        QCOMPARE(s->root->text(), root);
        QVERIFY(!s->waiting->isVisible() && !s->problem->isVisible());
        close(s);

        // Styles and colors are saved at once, but not what waits.
        s = dialog();
        const int height = w.table->verticalHeader()->defaultSectionSize();
        s->exclude->setPlainText("waits");
        s->style->setCurrentIndex(Look::Terminal);
        QVERIFY2(text().contains("style = \"terminal\"") && !text().contains("waits"), text().constData());
        QVERIFY(s->waiting->isVisible());
        s->undo->click();
        QVERIFY(w.table->verticalHeader()->defaultSectionSize() < height);
        QCOMPARE(w.filters->button(2)->text(), QString("video"));
        const QString fixed = QFontDatabase::systemFont(QFontDatabase::FixedFont).family();
        const QString usual = QFontDatabase::systemFont(QFontDatabase::GeneralFont).family();
        QVERIFY(fixed != usual);
        for (const QWidget *widget : std::initializer_list<QWidget *>{w.table, w.input, w.status, s->root, s->theme})
            QCOMPARE(widget->font().family(), fixed);
        s->theme->setCurrentIndex(1);
        QCOMPARE(QApplication::palette().color(QPalette::Base), QColor(0x1d2021));
        close(s);
        QCOMPARE(QApplication::palette().color(QPalette::Base), QColor(0x1d2021));
        QCOMPARE(w.style(), int(Look::Terminal));

        s = dialog();
        QCOMPARE(s->style->currentIndex(), int(Look::Terminal));
        s->theme->setCurrentIndex(0);
        s->style->setCurrentIndex(Look::Monokai);
        QCOMPARE(s->theme->currentIndex(), 1);
        QCOMPARE(QApplication::palette().color(QPalette::Base), QColor(0x2d2a2e));
        QVERIFY2(text().contains("style = \"monokai\"") && text().contains("theme = \"dark\""), text().constData());
        s->theme->setCurrentIndex(0);
        s->style->setCurrentIndex(Look::Ember);
        QCOMPARE(QApplication::palette().color(QPalette::Base), base);
        QCOMPARE(w.table->verticalHeader()->defaultSectionSize(), height);
        QCOMPARE(w.filters->button(2)->text(), QString("Video"));
        QCOMPARE(w.table->font().family(), usual);

        // Text only once it is complete. Enter must not close the window.
        s->fileManager->setFocus();
        QTest::keyClicks(s->fileManager, "dolphin");
        QVERIFY(!text().contains("dolphin"));
        QTest::keyClick(s->fileManager, Qt::Key_Return);
        QVERIFY(s && s->isVisible() && text().contains("file_manager = \"dolphin\""));
        s->fileManager->clear();
        close(s);
        QVERIFY2(!text().contains("dolphin"), text().constData());

        // Applying what is left out updates the index by itself.
        s = dialog();
        s->exclude->setPlainText("films\n\n  node_modules  \n");
        s->network->setPlainText("/mnt");
        QVERIFY(!text().contains("node_modules"));
        s->apply->click();
        QVERIFY(!s->waiting->isVisible() && !w.updateButton->isEnabled());
        QTRY_COMPARE_WITH_TIMEOUT(w.model->rowCount(), 0, 8000);
        for (const QByteArray &line : before.split('\n'))
            QVERIFY2(text().contains(line), text().constData());
        QVERIFY2(text().contains("exclude = [\"films\", \"node_modules\"]"), text().constData());
        // A blank line is no change.
        s->exclude->appendPlainText("\n");
        QVERIFY(!s->waiting->isVisible());
        close(s);

        // Closing asks what to do with the rest.
        s = dialog();
        QCOMPARE(s->exclude->toPlainText(), QString("films\nnode_modules"));
        const auto answer = [&](QMessageBox::StandardButton button) {
            s->reject();
            auto *ask = s->findChild<QMessageBox *>();
            QVERIFY(ask && s->isVisible());
            ask->button(button)->click();
        };
        s->exclude->setPlainText("other");
        answer(QMessageBox::Cancel);
        QTest::qWait(50);
        QVERIFY(s && s->isVisible() && s->waiting->isVisible());
        answer(QMessageBox::Discard);
        QTRY_VERIFY(!s);
        QVERIFY(text().contains("node_modules") && !text().contains("other"));
        s = dialog();
        s->exclude->clear();
        answer(QMessageBox::Apply);
        QTRY_VERIFY(!s);
        QTRY_VERIFY_WITH_TIMEOUT(w.model->rowCount() >= 3, 8000);
    }

    void rebuildsTheIndex() {
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() >= 3);
        w.openSettings();
        auto *s = w.findChild<Settings *>();
        QTRY_VERIFY(s->rebuild->isEnabled());
        const QString index = dir.path() + "/cache/angrysearch/index";
        const auto made = [&] { return QFileInfo(index).fileTime(QFile::FileBirthTime); };
        const auto answer = [&](const QString &text) {
            s->rebuild->click();
            auto *ask = s->findChild<QMessageBox *>();
            QVERIFY(ask);
            for (QAbstractButton *button : ask->buttons())
                if (button->text().remove('&') == text)
                    return button->click();
            QFAIL("no such button");
        };
        const QDateTime before = made();
        QVERIFY(before.isValid());
        answer("Cancel");
        QTest::qWait(100);
        QCOMPARE(made(), before);
        QVERIFY(s->rebuild->isEnabled());
        QTRY_VERIFY(!s->findChild<QMessageBox *>());
        answer("Rebuild");
        QVERIFY(!s->rebuild->isEnabled());
        QTRY_VERIFY(s->rebuild->isEnabled());
        QVERIFY(made().isValid() && made() != before);
        QTRY_VERIFY(w.model->rowCount() >= 3);
    }

    // Follows what the tests above did: the timer is on.
    void showsAndSwitchesTheTimer() {
        Window w;
        w.show();
        w.settingsButton->click();
        auto *s = w.findChild<Settings *>();
        QTRY_VERIFY2(s->timerStatus->text().startsWith("On."), qPrintable(s->timerStatus->text()));
        QVERIFY(s->timerStatus->text().contains(QRegularExpression("Last run: \\d+ days ago")));
        const auto color = [&] { return s->timerState->palette().color(QPalette::WindowText); };
        QVERIFY2(color().green() > color().red(), qPrintable(color().name()));
        QVERIFY(s->timerStatus->text().contains(QRegularExpression("Next run: in \\d+ min")));
        QCOMPARE(s->hourly->text(), QString("Turn off"));
        s->hourly->click();
        QTRY_VERIFY2(s->timerStatus->text().startsWith("Off."), qPrintable(s->timerStatus->text()));
        QCOMPARE(s->hourly->text(), QString("Turn on"));
        QVERIFY2(color().red() > color().green(), qPrintable(color().name()));
        // Switched by somebody else.
        QFile on(dir.path() + "/on"), refuse(dir.path() + "/refuse");
        QVERIFY(on.open(QIODevice::WriteOnly) && refuse.open(QIODevice::WriteOnly));
        QTRY_VERIFY(s->timerStatus->text().startsWith("On."));
        s->hourly->click();
        QTRY_VERIFY2(s->timerStatus->text().contains("could not turn off hourly updates: refused"),
                     qPrintable(s->timerStatus->text()));
        QVERIFY(refuse.remove());
    }

    void opensFoldersInTheChosenProgram() {
        const QString log = dir.path() + "/fm-log";
        script("fm", "printf '%s|' \"$@\" >> '" + log.toUtf8() + "'\n");
        const auto calls = [&] {
            QFile file(log);
            return file.open(QIODevice::ReadOnly) ? QString::fromUtf8(file.readAll()) : QString();
        };
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        w.openSettings();
        QPointer<Settings> s = w.findChild<Settings *>();
        s->fileManager->setText("fm --client -T");
        s->reject();
        QTRY_VERIFY(!s);
        const QByteArray before = opened();
        const QString expected = "--client|-T|" + root + "/films|";
        w.input->setText("big.mkv");
        QTRY_COMPARE(names(w), QStringList({"big.mkv"}));
        w.table->selectRow(0);
        w.openFolder();
        QTRY_COMPARE(calls(), expected);
        // Also when the result itself is a folder, but not for files.
        w.input->setText("films");
        w.filters->button(1)->click();
        QTRY_COMPARE(names(w), QStringList({"films"}));
        w.table->selectRow(0);
        w.openFile();
        QTRY_COMPARE(calls(), expected + expected);
        QCOMPARE(opened(), before);
        w.openSettings();
        s = w.findChild<Settings *>();
        s->fileManager->clear();
        s->reject();
        QTRY_VERIFY(!s);
    }

    void closesAfterOpening() {
        QFile broken(dir.path() + "/broken-opener");
        for (const bool wanted : {false, true}) {
            // Both the folder of a result and the result itself.
            for (const bool folder : {true, false}) {
                Window w;
                w.show();
                QTRY_VERIFY(w.model->rowCount() > 5);
                w.settingsButton->click();
                QPointer<Settings> s = w.findChild<Settings *>();
                QCOMPARE(s->closeOnOpen->isChecked(), wanted && !folder);
                s->closeOnOpen->setChecked(wanted);
                s->reject();
                QTRY_VERIFY(!s);
                w.input->setText("big.mkv");
                QTRY_COMPARE(w.model->rowCount(), 1);
                w.table->selectRow(0);
                const auto open = [&] { folder ? w.openFolder() : w.openFile(); };
                if (!wanted) {
                    open();
                    QTest::qWait(1300);
                    QVERIFY(w.isVisible());
                    continue;
                }
                // Stays to show what went wrong.
                QVERIFY(broken.open(QIODevice::WriteOnly));
                open();
                QTRY_VERIFY(w.status->text().contains("could not open"));
                QVERIFY(w.isVisible() && broken.remove());
                open();
                QTRY_VERIFY(!w.isVisible());
            }
        }
        Window w;
        w.openSettings();
        auto *s = w.findChild<Settings *>();
        QVERIFY(s->closeOnOpen->isChecked());
        s->closeOnOpen->setChecked(false);
        s->reject();
    }

    void changesTheTextSize() {
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        const QFont before = QApplication::font();
        const auto rowHeight = [&] { return w.table->verticalHeader()->defaultSectionSize(); };
        const int height = rowHeight(), dates = w.table->columnWidth(ResultsModel::Date);
        for (const int size : {24, 0}) {
            w.settingsButton->click();
            QPointer<Settings> s = w.findChild<Settings *>();
            s->textSize->setValue(size);
            s->reject();
            QTRY_VERIFY(!s);
            QCoreApplication::processEvents();
            if (size == 0)
                break;
            QCOMPARE(w.table->font().pointSize(), 24);
            QTRY_VERIFY(w.input->height() >= w.input->fontMetrics().height());
            QTRY_VERIFY(w.settingsButton->height() > w.settingsButton->iconSize().height());
            QVERIFY(w.settingsButton->iconSize().height() > 30);
            QTest::qWait(100);
            QVERIFY(rowHeight() > height + 8 && w.table->columnWidth(ResultsModel::Date) > dates);
            const QString shots = qEnvironmentVariable("ANGRY_SCREENSHOT");
            if (!shots.isEmpty())
                QVERIFY(w.grab().save(shots + ".large.png"));
        }
        QCOMPARE(QApplication::font(), before);
        QCOMPARE(rowHeight(), height);
    }

    // Only with ANGRY_BIG_INDEX, an index file made by angrysearch-bench.
    void staysFastWithMillions() {
        const QString big = qEnvironmentVariable("ANGRY_BIG_INDEX");
        if (big.isEmpty())
            QSKIP("no big index given");
        const QByteArray before = qgetenv("XDG_CACHE_HOME");
        const QString cache = dir.path() + "/big";
        QVERIFY(QDir(cache).mkpath("angrysearch"));
        QVERIFY(QFile::link(big, cache + "/angrysearch/index"));
        qputenv("XDG_CACHE_HOME", cache.toUtf8());
        Window w;
        qputenv("XDG_CACHE_HOME", before);
        w.show();
        QTRY_VERIFY_WITH_TIMEOUT(w.model->rowCount() > 0, 30000);
        for (int column : {ResultsModel::Path, ResultsModel::Size, ResultsModel::Date, ResultsModel::Name}) {
            w.input->setText("zzzzzz");
            QTRY_COMPARE(w.model->rowCount(), 0);
            if (w.table->horizontalHeader()->sortIndicatorSection() != column)
                clickHeader(w, column);
            for (const char *text : {"", "", "b", "bo", "books", "books m", "books mkv", "video:", "video:bo"}) {
                const bool video = QByteArray(text).startsWith("video:");
                w.filters->button(video ? 2 : 0)->click();
                w.input->setText("zzzzzz");
                QTRY_COMPARE(w.model->rowCount(), 0);
                QElapsedTimer timer;
                timer.start();
                w.input->setText(text + (video ? 6 : 0));
                while (w.model->rowCount() == 0 && timer.elapsed() < 10000)
                    QCoreApplication::processEvents(QEventLoop::WaitForMoreEvents, 5);
                const qint64 shown = timer.nsecsElapsed();
                w.table->viewport()->repaint();
                qInfo("column %d %-10s %8d rows, shown after %6.1f ms, painted in %5.1f ms, %s", column, text,
                      w.model->rowCount(), shown / 1e6, (timer.nsecsElapsed() - shown) / 1e6,
                      qPrintable(w.status->text()));
            }
        }
    }

    void iconsDiffer() {
        const QStringList kinds = {"a.mkv", "a.mp3", "a.jpg", "a.pdf",      "a.odt", "a.xlsx",
                                   "a.zip", "a.iso", "a.py",  "a.AppImage", "a.txt", "a"};
        for (const IconColors colors : {IconColors::MonokaiDark, IconColors::MonokaiLight, IconColors::Usual}) {
            useIconColors(colors);
            QList<QImage> seen = {iconFor("a", true).pixmap(19).toImage()};
            for (const QString &name : kinds) {
                const QImage icon = iconFor(name, false).pixmap(19).toImage();
                QVERIFY2(!seen.contains(icon), qPrintable(name));
                seen << icon;
            }
        }
        const QImage program = iconFor("a.AppImage", false).pixmap(19).toImage();
        for (const char *name : {"a.exe", "a.msi", "a.deb", "a.rpm", "a.jar"})
            QVERIFY2(iconFor(name, false).pixmap(19).toImage() == program, name);
        QCOMPARE(iconFor("b.MKV", false).pixmap(19).toImage(), iconFor("a.mp4", false).pixmap(19).toImage());
    }

    void looks() {
        const QString shots = qEnvironmentVariable("ANGRY_SCREENSHOT");
        if (shots.isEmpty())
            QSKIP("no place for screenshots given");
        const std::pair<const char *, int> samples[] = {
            {"films/dune-part-two.mkv", 42000}, {"films/dune-2021.mkv", 28000}, {"films/dune-1984.mkv", 9000},
            {"films/dune.epub", 900},           {"films/dune.pdf", 5000},       {"films/dune-cover.jpg", 2500},
            {"films/dune-theme.flac", 12000},   {"films/dune.zip", 7000},       {"films/dune.py", 40},
            {"films/dune", 10},                 {"films/dune.xlsx", 3000},      {"films/dune.iso", 20000},
            {"films/dune.AppImage", 15000},     {"films/dune.txt", 100}};
        for (const auto &[name, size] : samples)
            write(name, QByteArray(size, 'x'));
        QVERIFY(QDir(root).mkpath("books/dune"));
        const char *const styles[] = {".ember", ".soft", ".terminal", ".monokai"}, *const themes[] = {".desktop", ".dark", ".light"};
        Window w;
        w.show();
        w.updateButton->click();
        w.input->setText("dune");
        QTRY_VERIFY_WITH_TIMEOUT(w.model->rowCount() >= 15 && w.updateButton->isEnabled(), 8000);
        clickHeader(w, ResultsModel::Path);
        clickHeader(w, ResultsModel::Size);
        QTRY_COMPARE(names(w).value(0), QString("dune-part-two.mkv"));
        w.table->selectRow(1);
        for (int style = 0; style < 4; ++style) {
            for (int theme = 0; theme < 3; ++theme) {
                const QString name = shots + styles[style] + themes[theme];
                applyLook(style, theme, 0);
                QTest::qWait(50);
                QTest::mouseMove(w.table->viewport(), {300 + theme, w.table->rowViewportPosition(3) + 5});
                QTest::qWait(50);
                QVERIFY(w.grab().save(name + ".png"));
            }
            applyLook(style, 1, 0);
            w.openSettings();
            QTest::qWait(300);
            auto *s = w.findChild<Settings *>();
            s->allNetwork->setChecked(true);
            QVERIFY(s->waiting->isVisible());
            QVERIFY(s->grab().save(shots + styles[style] + ".settings.png"));
            delete s;
        }
        w.switchSearch();
        w.input->setText("dune");
        QTRY_COMPARE(w.model->rowCount(), 15);
        QTest::qWait(100);
        QVERIFY(w.grab().save(shots + ".name.png"));
        w.switchSearch();
        w.input->setText("^d.*k");
        QTRY_COMPARE(w.model->rowCount(), 3);
        w.outcome->show();
        QTest::qWait(100);
        QVERIFY(w.grab().save(shots + ".regex.png"));
        applyLook(0, 0, 0);
    }

    void outcomeFitsAnyTextSize() {
        const QString shots = qEnvironmentVariable("ANGRY_SCREENSHOT");
        const auto fits = [](const Window &w) {
            // Not only the text, but some room on both sides too.
            const QFontMetrics metrics(w.outcome->font());
            const int text = metrics.horizontalAdvance(w.outcome->text());
            return w.outcome->font().bold() && w.outcome->width() - 7 >= text + metrics.height() * 9 / 10 &&
                   w.outcome->height() - 6 >= metrics.height();
        };
        QFile config(dir.path() + "/config/angrysearch/angrysearch.toml");
        QVERIFY(config.open(QIODevice::ReadOnly));
        const QByteArray before = config.readAll();
        config.close();
        for (const int size : {8, 14, 24}) {
            // As at a start with these settings.
            QVERIFY(config.open(QIODevice::WriteOnly));
            config.write("[index]\nroot = \"" + root.toUtf8() + "\"\n[desktop]\nstyle = \"monokai\"\ntheme = \"dark\"\ntext_size = " + QByteArray::number(size));
            config.close();
            Window w;
            w.show();
            QTRY_VERIFY(w.model->rowCount() > 5);
            // A problem: there is nothing to index for a moment.
            QVERIFY(QDir().rename(root, root + "-away"));
            w.updateButton->click();
            QTRY_VERIFY(w.updateButton->isEnabled());
            QVERIFY(QDir().rename(root + "-away", root));
            QTRY_VERIFY(w.outcome->isVisible());
            QVERIFY(!w.age->property("lit").toBool());
            QTest::qWait(50);
            if (!shots.isEmpty())
                QVERIFY(w.grab().save(shots + ".pill" + QString::number(size) + ".png"));
            QVERIFY2(fits(w), qPrintable(QString::number(size)));
            if (!shots.isEmpty()) {
                w.openSettings();
                auto *s = w.findChild<Settings *>();
                s->exclude->setPlainText("node_modules");
                QTest::qWait(100);
                QVERIFY(s->grab().save(shots + ".settings" + QString::number(size) + ".png"));
                delete s;
            }
            for (const QWidget *part : w.findChildren<QWidget *>())
                if (part->isVisible() && part != w.input)
                    QVERIFY2(part->font().pointSize() == size, part->metaObject()->className());
            if (size == 24) {
                QTest::qWait(4000);
                QVERIFY(w.outcome->isVisible());
                QTRY_VERIFY_WITH_TIMEOUT(!w.outcome->isVisible(), 2500);
            }
        }
        QVERIFY(config.open(QIODevice::WriteOnly));
        config.write(before);
        config.close();
        applyLook(0, 0, 0);
    }

    void showsControlCharacters() {
        write("films/\nline\tbreak.mkv", "1");
        Window w;
        w.show();
        QTRY_VERIFY(w.model->rowCount() > 5);
        w.updateButton->click();
        w.input->setText("line break");
        QTRY_COMPARE_WITH_TIMEOUT(names(w), QStringList({QString::fromUtf8("\u21b5line\u2409break.mkv")}), 8000);
        // The real name is what gets copied.
        w.table->selectRow(0);
        w.copyPath();
        QCOMPARE(QApplication::clipboard()->text(), root + "/films/\nline\tbreak.mkv");
        QVERIFY(QFile::remove(root + "/films/\nline\tbreak.mkv"));
    }

    void secondStartShowsTheFirstWindow() {
        const QString program = QCoreApplication::applicationDirPath() + "/angrysearch";
        const QString folder = dir.path() + "/run";
        const auto open = [&] { return QDir(folder).entryList(QDir::System | QDir::Files).size() == 1; };
        QProcess first, second, third;
        first.start(program, QStringList());
        QTRY_VERIFY(open());
        second.start(program, QStringList());
        QVERIFY(second.waitForFinished(5000));
        QCOMPARE(second.exitCode(), 0);
        QCOMPARE(first.state(), QProcess::Running);

        // After a crash the next one opens its own window.
        first.kill();
        QVERIFY(first.waitForFinished());
        QVERIFY(open());
        third.start(program, QStringList());
        QVERIFY(!third.waitForFinished(1000));
        second.start(program, QStringList());
        QVERIFY(second.waitForFinished(5000));
        QCOMPARE(third.state(), QProcess::Running);
        third.kill();
        third.waitForFinished();
    }

    void comesForward() {
        Window w;
        w.show();
        w.input->setText("dune");
        w.table->setFocus();
        w.showMinimized();
        w.comeForward("token");
        QCOMPARE(qgetenv("XDG_ACTIVATION_TOKEN"), QByteArray("token"));
        qunsetenv("XDG_ACTIVATION_TOKEN");
        QVERIFY(!w.isMinimized() && w.isVisible());
        QTRY_VERIFY(w.input->hasFocus());
        QCOMPARE(w.input->selectedText(), QString("dune"));
    }

    void reportsBrokenSettings() {
        const QByteArray before = qgetenv("XDG_CONFIG_HOME");
        QVERIFY(QDir(dir.path()).mkpath("broken/angrysearch"));
        QFile config(dir.path() + "/broken/angrysearch/angrysearch.toml");
        QVERIFY(config.open(QIODevice::WriteOnly));
        config.write("exlude = []");
        config.close();
        qputenv("XDG_CONFIG_HOME", (dir.path() + "/broken").toUtf8());
        Window w;
        qputenv("XDG_CONFIG_HOME", before);
        QVERIFY(w.error.contains("exlude"));
    }
};

QTEST_MAIN(WindowTest)
#include "test.moc"
