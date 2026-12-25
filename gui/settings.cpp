#include "settings.h"

#include "look.h"
#include "results.h"

#include <QCheckBox>
#include <QComboBox>
#include <QDialogButtonBox>
#include <QFileDialog>
#include <QFormLayout>
#include <QKeyEvent>
#include <QLabel>
#include <QLineEdit>
#include <QMessageBox>
#include <QPlainTextEdit>
#include <QPushButton>
#include <QScreen>
#include <QSpinBox>
#include <QStyle>
#include <QTimer>
#include <tuple>

namespace {

constexpr int smallestText = 6;

QPlainTextEdit *lines(const QString &hint) {
    auto *edit = new QPlainTextEdit;
    edit->setPlaceholderText(hint);
    edit->setLineWrapMode(QPlainTextEdit::NoWrap);
    edit->setTabChangesFocus(true);
    return edit;
}

QWidget *group(const QString &title, QLayout *layout) {
    auto *box = new QWidget;
    auto *heading = new QLabel(title);
    heading->setObjectName(QStringLiteral("heading"));
    layout->setContentsMargins(0, 0, 0, 12);
    auto *outer = new QVBoxLayout(box);
    outer->setContentsMargins(0, 0, 0, 0);
    outer->addWidget(heading);
    outer->addLayout(layout);
    return box;
}

}  // namespace

Settings::Settings(Angry *engine, QWidget *parent) : QDialog(parent), engine(engine) {
    setWindowTitle(tr("Settings"));
    const QString drives = toString(angry_network_drives(engine));
    mounted = drives.split('\n', Qt::SkipEmptyParts);

    style = new QComboBox;
    style->addItems({tr("Ember"), tr("Soft"), tr("Terminal"), tr("Monokai")});
    theme = new QComboBox;
    theme->addItems({tr("System"), tr("Dark"), tr("Light")});
    fileManager = new QLineEdit;
    fileManager->setPlaceholderText(tr("System default"));
    fileManager->setToolTip(tr("Opens folders. Options allowed: dolphin --new-window"));
    auto *look = new QFormLayout;
    look->addRow(tr("Style"), style);
    look->addRow(tr("Colors"), theme);
    textSize = new QSpinBox;
    // The value below the smallest size stands for the desktop's.
    textSize->setRange(smallestText - 1, 48);
    textSize->setSpecialValueText(tr("System"));
    textSize->setSuffix(tr(" pt"));
    look->addRow(tr("Text size"), textSize);
    look->addRow(tr("File manager"), fileManager);
    closeOnOpen = new QCheckBox(tr("Close after opening"));
    look->addRow(closeOnOpen);

    root = new QLineEdit;
    auto *choose = new QPushButton(tr("Browse"));
    choose->setAutoDefault(false);
    connect(choose, &QPushButton::clicked, this, &Settings::browse);
    auto *rootRow = new QHBoxLayout;
    rootRow->addWidget(root);
    rootRow->addWidget(choose);
    exclude = lines(tr("One per line: name, parent/name or /full/path"));
    auto *where = new QFormLayout;
    where->addRow(tr("Index from"), rootRow);
    where->addRow(tr("Exclude"), exclude);

    allNetwork = new QCheckBox(tr("Index all of the network drives"));
    allNetwork->setToolTip(tr("On: every network drive (Samba, NFS, sshfs...), future ones too.\n"
                              "Off: only those listed below.\n"
                              "\"Exclude\" applies either way."));
    network = lines(tr("One per line, includes mounts below: /mnt"));
    connect(allNetwork, &QCheckBox::toggled, network, &QWidget::setDisabled);
    auto *now = new QLabel(mounted.isEmpty() ? tr("None mounted.")
                                             : tr("Mounted: %1").arg(mounted.join(QStringLiteral(", "))));
    now->setTextFormat(Qt::PlainText);
    now->setWordWrap(true);
    addMounted = new QPushButton(tr("Add these"));
    addMounted->setAutoDefault(false);
    addMounted->setVisible(!mounted.isEmpty());
    connect(allNetwork, &QCheckBox::toggled, addMounted, &QWidget::setDisabled);
    connect(addMounted, &QPushButton::clicked, this, &Settings::addMountedDrives);
    auto *nowRow = new QHBoxLayout;
    nowRow->addWidget(now, 1);
    nowRow->addWidget(addMounted);
    auto *drivesLayout = new QVBoxLayout;
    drivesLayout->addWidget(allNetwork);
    drivesLayout->addWidget(network);
    drivesLayout->addLayout(nowRow);

    timerStatus = new QLabel;
    timerStatus->setTextFormat(Qt::PlainText);
    timerStatus->setTextInteractionFlags(Qt::TextSelectableByMouse);
    timerStatus->setWordWrap(true);
    hourly = new QPushButton;
    hourly->setAutoDefault(false);
    connect(hourly, &QPushButton::clicked, this, [this] {
        // At once, as this is not part of the settings file.
        angry_set_hourly(this->engine, angry_hourly(this->engine) != 1);
        showTimer();
    });
    auto *updates = new QHBoxLayout;
    // Green or red, for a look from afar.
    timerState = new QLabel(QStringLiteral("\u25cf"));
    timerState->setObjectName(QStringLiteral("state"));
    updates->addWidget(timerState, 0, Qt::AlignTop);
    updates->addWidget(timerStatus, 1);
    updates->addWidget(hourly, 0, Qt::AlignTop);
    // The answers arrive while the dialog is open.
    auto *watch = new QTimer(this);
    connect(watch, &QTimer::timeout, this, [this, ticks = 0]() mutable {
        if (++ticks % 8 == 0)
            angry_check_timer(this->engine);
        showTimer();
        rebuild->setEnabled(!angry_updating(this->engine));
    });
    watch->start(250);
    angry_check_timer(engine);
    showTimer();

    problem = new QLabel;
    problem->setTextFormat(Qt::PlainText);
    problem->setWordWrap(true);
    problem->hide();
    waiting = new QWidget;
    auto *waitingText = new QLabel(tr("Not applied"));
    undo = new QPushButton(tr("Undo"));
    apply = new QPushButton(tr("Apply and update"));
    apply->setObjectName(QStringLiteral("apply"));
    auto *waitingRow = new QHBoxLayout(waiting);
    waitingRow->setContentsMargins(0, 0, 0, 12);
    waitingRow->addWidget(waitingText, 1);
    waitingRow->addWidget(undo);
    waitingRow->addWidget(apply);
    // Nothing may jump when it appears.
    QSizePolicy keepsPlace = waiting->sizePolicy();
    keepsPlace.setRetainSizeWhenHidden(true);
    waiting->setSizePolicy(keepsPlace);
    connect(undo, &QPushButton::clicked, this, [this] {
        showFolders(savedFolders);
        showProblem(QString());
    });
    connect(apply, &QPushButton::clicked, this, &Settings::applyFolders);

    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Close);
    auto *file = buttons->addButton(tr("Config file"), QDialogButtonBox::ResetRole);
    file->setToolTip(toString(angry_settings_path(engine)));
    connect(file, &QPushButton::clicked, this, [this] {
        if (folders() != savedFolders)
            return showProblem(tr("Apply or undo the changes first."));
        applyRest();
        angry_edit_settings(this->engine);
        // What is shown here would be outdated once the file is edited.
        reject();
    });
    rebuild = buttons->addButton(tr("Rebuild index"), QDialogButtonBox::ResetRole);
    rebuild->setToolTip(tr("Delete the index, scan everything again.\nForgets locked folders and missing drives."));
    connect(rebuild, &QPushButton::clicked, this, &Settings::askToRebuild);
    connect(buttons, &QDialogButtonBox::rejected, this, &Settings::reject);
    // Enter in a text box must not press any of them.
    for (QPushButton *button : {undo, apply, file, rebuild, buttons->button(QDialogButtonBox::Close)})
        button->setAutoDefault(false);

    auto *layout = new QVBoxLayout(this);
    layout->setContentsMargins(20, 16, 20, 16);
    layout->addWidget(group(tr("Desktop"), look));
    layout->addWidget(group(tr("Files"), where));
    layout->addWidget(group(tr("Network drives"), drivesLayout));
    layout->addWidget(problem);
    layout->addWidget(waiting);
    layout->addWidget(group(tr("Hourly updates"), updates));
    layout->addWidget(buttons);

    AngrySettings s;
    const AngryText failed = angry_settings(engine, &s);
    style->setCurrentIndex(s.style);
    theme->setCurrentIndex(s.theme);
    textSize->setValue(s.text_size > 0 ? s.text_size : textSize->minimum());
    // Not after each digit.
    textSize->setKeyboardTracking(false);
    fileManager->setText(toString(s.file_manager));
    closeOnOpen->setChecked(s.close_on_open);
    showFolders({toString(s.root), toString(s.exclude), toString(s.network), s.include_network});
    savedFolders = folders();
    savedRest = rest();
    waiting->hide();
    showProblem(toString(failed));
    fitToText();
    // Less the title and bars of a desktop.
    resize(620, std::min(sizeHint().height(), screen()->availableGeometry().height() - 80));

    // Monokai is all about its colors, so choosing it chooses them too.
    connect(style, &QComboBox::currentIndexChanged, this, [this](int chosen) {
        if (chosen == Look::Monokai && theme->currentIndex() == 0)
            theme->setCurrentIndex(1);
    });
    for (QComboBox *box : {style, theme})
        connect(box, &QComboBox::currentIndexChanged, this, &Settings::applyRest);
    connect(textSize, &QSpinBox::valueChanged, this, &Settings::applyRest);
    connect(closeOnOpen, &QCheckBox::toggled, this, &Settings::applyRest);
    connect(fileManager, &QLineEdit::editingFinished, this, &Settings::applyRest);

    const auto changed = [this] { waiting->setVisible(folders() != savedFolders); };
    connect(root, &QLineEdit::textChanged, this, changed);
    connect(root, &QLineEdit::returnPressed, this, &Settings::applyFolders);
    connect(allNetwork, &QCheckBox::toggled, this, changed);
    for (QPlainTextEdit *edit : {exclude, network})
        connect(edit, &QPlainTextEdit::textChanged, this, changed);
}

// As the engine takes them, so that a blank line does not count as a change.
static QString trimmedLines(const QPlainTextEdit *edit) {
    QStringList out;
    for (const QString &line : edit->toPlainText().split('\n'))
        if (!line.trimmed().isEmpty())
            out << line.trimmed();
    return out.join('\n');
}

Settings::Folders Settings::folders() const {
    return {root->text().trimmed(), trimmedLines(exclude), trimmedLines(network), allNetwork->isChecked()};
}

Settings::Rest Settings::rest() const {
    const int size = textSize->value() < smallestText ? 0 : textSize->value();
    return {style->currentIndex(), theme->currentIndex(), size, fileManager->text().trimmed(), closeOnOpen->isChecked()};
}

void Settings::showFolders(const Folders &folders) {
    root->setText(folders.root);
    exclude->setPlainText(folders.exclude);
    network->setPlainText(folders.network);
    allNetwork->setChecked(folders.allNetwork);
}

bool Settings::save(const Folders &folders, const Rest &rest) {
    const QByteArray rootText = folders.root.toUtf8(), excludeText = folders.exclude.toUtf8(),
                     networkText = folders.network.toUtf8(), managerText = rest.fileManager.toUtf8();
    const AngrySettings s{toText(rootText),    toText(excludeText), toText(networkText),
                          toText(managerText), folders.allNetwork,  rest.theme,
                          rest.textSize,       rest.closeOnOpen,    rest.style};
    const QString failed = toString(angry_save_settings(engine, &s));
    showProblem(failed);
    if (!failed.isEmpty())
        return false;
    savedFolders = folders;
    savedRest = rest;
    emit applied();
    return true;
}

void Settings::applyRest() {
    const Rest now = rest(), before = savedRest;
    if (now == before || !save(savedFolders, now))
        return;
    if (std::tie(now.style, now.theme, now.textSize) != std::tie(before.style, before.theme, before.textSize)) {
        applyLook(now.style, now.theme, now.textSize);
        fitToText();
    }
}

bool Settings::applyFolders() {
    const Folders now = folders();
    if (now != savedFolders && !save(now, savedRest))
        return false;
    waiting->hide();
    return true;
}

void Settings::fitToText() {
    // They give way first where the screen is not high enough.
    for (QPlainTextEdit *edit : {exclude, network}) {
        edit->setMinimumHeight(edit->fontMetrics().lineSpacing() * 5 / 2);
        edit->setMaximumHeight(edit->fontMetrics().lineSpacing() * 5);
    }
}

void Settings::keyPressEvent(QKeyEvent *event) {
    // As in the terminal version, the key that opens it closes it too.
    if (event->key() == Qt::Key_F12)
        return reject();
    QDialog::keyPressEvent(event);
}

void Settings::reject() {
    // The box may still have the focus.
    applyRest();
    if (folders() == savedFolders)
        return QDialog::reject();
    auto *ask = new QMessageBox(QMessageBox::Question, tr("Settings"), tr("Apply changes to folders and drives?"),
                                QMessageBox::Apply | QMessageBox::Discard | QMessageBox::Cancel, this);
    ask->setAttribute(Qt::WA_DeleteOnClose);
    ask->setDefaultButton(QMessageBox::Apply);
    connect(ask, &QMessageBox::buttonClicked, this, [this, ask](QAbstractButton *button) {
        const auto chosen = ask->standardButton(button);
        // If applying fails, this stays open and says why.
        if (chosen == QMessageBox::Discard || (chosen == QMessageBox::Apply && applyFolders()))
            QDialog::reject();
    });
    ask->open();
}

void Settings::askToRebuild() {
    if (folders() != savedFolders)
        return showProblem(tr("Apply or undo the changes first."));
    auto *ask = new QMessageBox(QMessageBox::Question, tr("Rebuild index"),
                                tr("Delete the index and scan everything again?"), QMessageBox::Cancel, this);
    ask->setInformativeText(tr("Forgets files in locked folders and on missing drives."));
    ask->setAttribute(Qt::WA_DeleteOnClose);
    auto *yes = ask->addButton(tr("Rebuild"), QMessageBox::AcceptRole);
    ask->setDefaultButton(QMessageBox::Cancel);
    connect(yes, &QPushButton::clicked, this, [this] {
        angry_rebuild(engine);
        rebuild->setEnabled(!angry_updating(engine));
        emit applied();
    });
    ask->open();
}

void Settings::showTimer() {
    const int on = angry_hourly(engine);
    hourly->setText(on == 1 ? tr("Turn off") : tr("Turn on"));
    hourly->setEnabled(on >= 0);
    if (timerState->property("on") != QVariant(on == 1)) {
        timerState->setProperty("on", on == 1);
        // The style sheet goes by it.
        timerState->style()->unpolish(timerState);
        timerState->style()->polish(timerState);
    }
    const QString text = toString(angry_timer_status(engine));
    // Setting it would clear what is selected in it.
    if (text != timerStatus->text())
        timerStatus->setText(text);
}

void Settings::showProblem(const QString &text) {
    problem->setText(text);
    problem->setVisible(!text.isEmpty());
}

void Settings::addMountedDrives() {
    QStringList wanted = network->toPlainText().split('\n', Qt::SkipEmptyParts);
    for (const QString &drive : mounted) {
        const bool covered = std::any_of(wanted.cbegin(), wanted.cend(), [&](const QString &w) {
            const QString folder = w.trimmed();
            return drive == folder || drive.startsWith(folder.endsWith('/') ? folder : folder + '/');
        });
        if (!covered)
            wanted << drive;
    }
    network->setPlainText(wanted.join('\n'));
}

void Settings::browse() {
    const QString folder = QFileDialog::getExistingDirectory(this, tr("Index from"), root->text());
    if (!folder.isEmpty())
        root->setText(folder);
}
