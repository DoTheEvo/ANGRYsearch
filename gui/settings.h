// Edits ~/.config/angrysearch/angrysearch.toml. Most settings apply at once.
// Those on what is indexed wait for a button, as half a path is of no use and
// every change of them starts an update.
#pragma once

#include "angry.h"

#include <QDialog>

class QCheckBox;
class QComboBox;
class QLabel;
class QLineEdit;
class QPlainTextEdit;
class QPushButton;
class QSpinBox;

class Settings : public QDialog {
    Q_OBJECT

public:
    // The engine must outlive the dialog.
    Settings(Angry *engine, QWidget *parent);

    QComboBox *style, *theme;
    QLineEdit *root, *fileManager;
    QPlainTextEdit *exclude, *network;
    QSpinBox *textSize;
    QCheckBox *allNetwork, *closeOnOpen;
    QPushButton *addMounted, *hourly, *apply, *undo, *rebuild;
    // Only visible while changes wait to be applied.
    QWidget *waiting;
    QLabel *timerState, *timerStatus, *problem;

public slots:
    // Close, but ask first if changes are waiting.
    void reject() override;

signals:
    // An update may have started.
    void applied();

protected:
    void keyPressEvent(QKeyEvent *event) override;

private:
    struct Folders {
        QString root, exclude, network;
        bool allNetwork;
        bool operator==(const Folders &) const = default;
    };
    struct Rest {
        int style, theme, textSize;
        QString fileManager;
        bool closeOnOpen;
        bool operator==(const Rest &) const = default;
    };
    Folders folders() const;
    Rest rest() const;
    void showFolders(const Folders &folders);
    void applyRest();
    bool applyFolders();
    bool save(const Folders &folders, const Rest &rest);
    void fitToText();
    void showTimer();
    void showProblem(const QString &text);
    void addMountedDrives();
    void askToRebuild();
    void browse();

    Angry *engine;
    QStringList mounted;
    // As in the file.
    Folders savedFolders{};
    Rest savedRest{};
};
