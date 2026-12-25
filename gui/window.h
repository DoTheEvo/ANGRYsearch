#pragma once

#include "angry.h"

#include <QLabel>
#include <QMainWindow>
#include <QTimer>
#include <atomic>

class QButtonGroup;
class QHBoxLayout;
class QLineEdit;
class QPushButton;
class QToolButton;
class ResultsModel;
class ResultsTable;

class Window : public QMainWindow {
    Q_OBJECT

public:
    Window();
    ~Window() override;

    // Not empty if the settings are broken. The window is of no use then.
    QString error;
    int style() const;
    int theme() const;
    int textSize() const;

    QLineEdit *input = nullptr;
    QToolButton *updateButton = nullptr, *settingsButton = nullptr;
    // One of them is always on. Their ids are as for angry_show_only.
    QButtonGroup *filters = nullptr;
    ResultsTable *table = nullptr;
    ResultsModel *model = nullptr;
    QLabel *status = nullptr;
    // In the right corner, highlighted for a moment after an update.
    QLabel *age = nullptr, *offline = nullptr;
    // Next to it once an update ended.
    QLabel *outcome = nullptr;
    // At the right end, for a moment at the start.
    QLabel *notice = nullptr;

public slots:
    // Show the window wherever it is, ready for typing. See Single for `token`.
    void comeForward(const QByteArray &token);
    // Full path, name, regex, and round again.
    void switchSearch();
    void openSettings();
    void openFile();
    void openFolder();
    void copyPath();
    void copyFile();

protected:
    void closeEvent(QCloseEvent *event) override;
    void changeEvent(QEvent *event) override;
    bool eventFilter(QObject *watched, QEvent *event) override;

private:
    void build();
    void poll();
    void search();
    void showSearchBy();
    void sortBy(int column);
    void showOrder();
    void showStatus();
    void refresh();
    void update();
    void fitToText();
    void restyle();
    void enterTable();
    void focusInput();
    void showMenu(const QPoint &at);
    void remember();
    void restore();
    QString statePath();

    Angry *engine = nullptr;
    std::atomic<bool> pollPending = false;
    size_t by = 0;
    QLabel *searchIcon = nullptr, *bySign = nullptr;
    QHBoxLayout *field = nullptr, *kindRow = nullptr;
    // Between LookChange::begins and done.
    bool lookChanging = false;
    // The pending results were asked for, so the list starts from the top.
    bool fromTop = true;
    QTimer timer;
};
