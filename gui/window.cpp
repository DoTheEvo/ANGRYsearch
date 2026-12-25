#include "window.h"

#include "icons.h"
#include "look.h"
#include "results.h"
#include "settings.h"

#include <QAction>
#include <QApplication>
#include <QButtonGroup>
#include <QClipboard>
#include <QCloseEvent>
#include <QFile>
#include <QHBoxLayout>
#include <QHeaderView>
#include <QLabel>
#include <QLineEdit>
#include <QMenu>
#include <QMimeData>
#include <QPushButton>
#include <QScrollBar>
#include <QSettings>
#include <QShortcut>
#include <QStatusBar>
#include <QStyle>
#include <QToolButton>
#include <QVBoxLayout>

#ifdef ANGRY_XCB
#include <cstdlib>
#include <cstring>
#include <xcb/xcb.h>
#endif

Window::Window() {
    const auto notify = [](void *context) {
        auto *window = static_cast<Window *>(context);
        // Many events may come at once, but one poll handles them all.
        if (!window->pollPending.exchange(true))
            QMetaObject::invokeMethod(window, [window] { window->poll(); }, Qt::QueuedConnection);
    };
    const auto failed = [](void *context, AngryText why) {
        static_cast<Window *>(context)->error = toString(why);
    };
    engine = angry_new(notify, this, failed);
    if (!engine)
        return;
    // First, as Qt does not pass a new font on to widgets that have a style
    // sheet but were never shown.
    applyLook(style(), theme(), textSize());
    build();
}

Window::~Window() {
    // Its threads stop calling before anything else goes away.
    angry_free(engine);
}

void Window::build() {
    setWindowTitle(QStringLiteral("ANGRYsearch"));
    setWindowIcon(QIcon::fromTheme(QStringLiteral("angrysearch"), QIcon::fromTheme(QStringLiteral("system-search"))));
    resize(1000, 640);

    input = new QLineEdit;
    input->setObjectName(QStringLiteral("search"));
    searchIcon = new QLabel;
    bySign = new QLabel(tr("regex"));
    bySign->setObjectName(QStringLiteral("by"));
    input->installEventFilter(this);

    updateButton = new QToolButton;
    updateButton->setAccessibleName(tr("Update"));
    updateButton->setFocusPolicy(Qt::TabFocus);
    connect(updateButton, &QToolButton::clicked, this, &Window::update);

    settingsButton = new QToolButton;
    settingsButton->setToolTip(tr("Settings"));
    settingsButton->setAccessibleName(tr("Settings"));
    settingsButton->setFocusPolicy(Qt::TabFocus);
    connect(settingsButton, &QToolButton::clicked, this, &Window::openSettings);

    model = new ResultsModel(engine, this);
    table = new ResultsTable;
    table->setModel(model);
    table->setContextMenuPolicy(Qt::CustomContextMenu);
    status = new QLabel;
    status->setObjectName(QStringLiteral("status"));
    status->setTextFormat(Qt::PlainText);
    status->setTextInteractionFlags(Qt::TextSelectableByMouse);
    // Long messages must not widen the window.
    status->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Preferred);
    outcome = new QLabel;
    outcome->setObjectName(QStringLiteral("outcome"));
    outcome->setTextFormat(Qt::PlainText);
    outcome->setText("! " + toString(angry_outcome_text(engine)));
    outcome->hide();
    statusBar()->addWidget(outcome);
    statusBar()->addWidget(status, 1);
    notice = new QLabel;
    notice->setObjectName(QStringLiteral("notice"));
    notice->setTextFormat(Qt::PlainText);
    notice->hide();
    statusBar()->addPermanentWidget(notice);
    offline = new QLabel;
    offline->setObjectName(QStringLiteral("offline"));
    offline->setTextFormat(Qt::PlainText);
    // Rather cut off than widening the window.
    offline->setMinimumWidth(1);
    statusBar()->addPermanentWidget(offline);
    age = new QLabel;
    age->setObjectName(QStringLiteral("age"));
    age->setTextFormat(Qt::PlainText);
    statusBar()->addPermanentWidget(age);
    statusBar()->setSizeGripEnabled(false);

    // Backgrounds of plain widgets are only drawn when asked for.
    const auto strip = [](const char *name) {
        auto *widget = new QWidget;
        widget->setObjectName(QLatin1String(name));
        widget->setAttribute(Qt::WA_StyledBackground);
        return widget;
    };
    QWidget *bar = strip("top");
    auto *rows = new QVBoxLayout(bar);
    rows->setContentsMargins(ResultsTable::padding, 8, 8, 8);
    rows->setSpacing(6);
    auto *top = new QHBoxLayout;
    top->setSpacing(4);
    QWidget *box = strip("field");
    field = new QHBoxLayout(box);
    field->setSpacing(10);
    field->addWidget(searchIcon);
    field->addWidget(input);
    field->addWidget(bySign, 0, Qt::AlignVCenter);
    top->addWidget(box);
    top->addWidget(updateButton);
    top->addWidget(settingsButton);
    rows->addLayout(top);

    auto *kinds = new QWidget;
    // Large text must not widen the window.
    kinds->setMinimumWidth(1);
    kindRow = new QHBoxLayout(kinds);
    kindRow->setContentsMargins(0, 0, 0, 0);
    filters = new QButtonGroup(this);
    for (const QString &name :
         {tr("All"), tr("Folders"), tr("Video"), tr("Audio"), tr("Images"), tr("Documents")}) {
        const int id = int(filters->buttons().size());
        auto *button = new QToolButton;
        button->setObjectName(QStringLiteral("filter"));
        button->setAccessibleName(name);
        button->setCheckable(true);
        button->setChecked(id == 0);
        button->setFocusPolicy(Qt::TabFocus);
        const QKeySequence keys(Qt::CTRL | Qt::Key(Qt::Key_1 + id));
        button->setToolTip(keys.toString(QKeySequence::NativeText) + '\n' + tr("Alt+Left, Alt+Right: previous, next"));
        connect(new QShortcut(keys, this), &QShortcut::activated, button, &QToolButton::click);
        filters->addButton(button, id);
        kindRow->addWidget(button);
    }
    kindRow->addStretch();
    // The plain arrows are for the text.
    for (const auto &[key, step] : {std::pair(Qt::Key_Left, -1), std::pair(Qt::Key_Right, 1)}) {
        connect(new QShortcut(Qt::ALT | key, this), &QShortcut::activated, this, [this, step] {
            const int count = int(filters->buttons().size());
            filters->button((filters->checkedId() + step + count) % count)->click();
        });
    }
    connect(filters, &QButtonGroup::idClicked, this, [this](int id) {
        fromTop = true;
        angry_show_only(engine, size_t(id));
    });
    rows->addWidget(kinds);
    auto *layout = new QVBoxLayout;
    layout->setContentsMargins(0, 0, 0, 0);
    layout->setSpacing(0);
    layout->addWidget(bar);
    layout->addWidget(table);
    auto *center = new QWidget;
    center->setLayout(layout);
    setCentralWidget(center);

    QHeaderView *header = table->horizontalHeader();
    const int letter = fontMetrics().averageCharWidth();
    header->resizeSection(ResultsModel::Name, 40 * letter);
    header->resizeSection(ResultsModel::Size, 13 * letter);
    header->resizeSection(ResultsModel::Date, 21 * letter);
    header->setSectionResizeMode(ResultsModel::Path, QHeaderView::Stretch);

    connect(input, &QLineEdit::textChanged, this, &Window::search);
    connect(input, &QLineEdit::returnPressed, this, &Window::enterTable);
    connect(header, &QHeaderView::sectionClicked, this, &Window::sortBy);
    for (int column = 0; column < ResultsModel::ColumnCount; ++column)
        connect(new QShortcut(Qt::Key_F1 + column, this), &QShortcut::activated, this, [this, column] { sortBy(column); });
    connect(table, &QTableView::doubleClicked, this, [this](const QModelIndex &index) {
        index.column() == ResultsModel::Path ? openFolder() : openFile();
    });
    connect(table, &QWidget::customContextMenuRequested, this, &Window::showMenu);
    connect(table, &ResultsTable::openRequested, this, &Window::openFile);
    connect(table, &ResultsTable::folderRequested, this, &Window::openFolder);
    connect(table, &ResultsTable::copyRequested, this, &Window::copyFile);
    connect(table, &ResultsTable::left, this, [this] { input->setFocus(); });
    connect(table, &ResultsTable::typed, this, [this](const QString &text) {
        input->setFocus();
        input->insert(text);
    });
    connect(table->verticalScrollBar(), &QScrollBar::valueChanged, this, &Window::refresh);

    const auto shortcut = [this](const QKeySequence &keys, auto action) {
        connect(new QShortcut(keys, this), &QShortcut::activated, this, action);
    };
    for (const QKeySequence &keys : {QKeySequence(Qt::Key_F6), QKeySequence(Qt::CTRL | Qt::Key_L),
                                     QKeySequence(Qt::ALT | Qt::Key_D)})
        shortcut(keys, &Window::focusInput);
    // The same key as in the terminal version.
    shortcut(Qt::Key_F12, &Window::openSettings);
    shortcut(Qt::CTRL | Qt::Key_Comma, &Window::openSettings);
    shortcut(Qt::Key_F5, &Window::update);
    shortcut(Qt::Key_F8, &Window::switchSearch);
    shortcut(Qt::Key_Escape, &QWidget::close);
    shortcut(Qt::CTRL | Qt::Key_Q, &QWidget::close);
    shortcut(Qt::CTRL | Qt::Key_O, &Window::openFolder);
    shortcut(Qt::CTRL | Qt::Key_Y, &Window::copyPath);
    shortcut(Qt::CTRL | Qt::Key_W, [this] {
        input->setFocus();
        input->cursorWordBackward(true);
        input->del();
    });

    connect(&timer, &QTimer::timeout, this, [this] {
        angry_check_index(engine);
        showStatus();
    });
    connect(LookChange::instance(), &LookChange::begins, this, [this] {
        lookChanging = true;
        setStyleSheet(QString());
    });
    connect(LookChange::instance(), &LookChange::done, this, [this] {
        lookChanging = false;
        restyle();
    });
    restore();
    showSearchBy();
    restyle();
    fitToText();
    showOrder();
    showStatus();
    input->setFocus();
}

int Window::style() const {
    return engine ? angry_style(engine) : 0;
}

int Window::theme() const {
    return engine ? angry_theme(engine) : 0;
}

int Window::textSize() const {
    return engine ? angry_text_size(engine) : 0;
}

void Window::changeEvent(QEvent *event) {
    QMainWindow::changeEvent(event);
    if (!table || lookChanging)
        return;
    if (event->type() == QEvent::PaletteChange)
        restyle();
    if (event->type() == QEvent::FontChange)
        fitToText();
}

void Window::restyle() {
    const Look look = Look::now();
    const QString css = look.styleSheet();
    // Setting it brings about another change of the palette.
    if (css == styleSheet())
        return;
    setStyleSheet(css);
    const bool terminal = look.style == Look::Terminal, soft = look.style == Look::Soft;
    field->setContentsMargins(soft ? 10 : 0, soft ? 2 : 0, soft ? 10 : 0, soft ? 2 : 0);
    kindRow->setSpacing(terminal ? 16 : 6);
    for (QAbstractButton *button : filters->buttons()) {
        const QString name = button->accessibleName();
        button->setText(terminal ? name.toLower() : name);
    }
    table->fitRows();
    updateButton->setIcon(glyph(Glyph::Refresh, look.muted));
    settingsButton->setIcon(glyph(Glyph::Gear, look.muted));
    fitToText();
}

void Window::fitToText() {
    const QFontMetrics metrics(table->font());
    QFont large = font();
    if (large.pointSizeF() > 0)
        large.setPointSizeF(large.pointSizeF() * 1.25);
    else
        large.setPixelSize(large.pixelSize() * 5 / 4);
    input->setFont(large);
    const int icon = std::max(QFontMetrics(large).height(), 16);
    for (QToolButton *button : {updateButton, settingsButton})
        button->setIconSize(QSize(icon, icon));
    const Look look = Look::now();
    const bool terminal = look.style == Look::Terminal, soft = look.style == Look::Soft;
    searchIcon->setPixmap(glyph(terminal ? Glyph::Prompt : Glyph::Search, soft ? look.muted : look.accent).pixmap(QSize(icon, icon), devicePixelRatio()));
    // Sizes and dates are of no use when cut off.
    const std::pair<int, QString> widest[] = {{ResultsModel::Size, QStringLiteral("1023.9 MiB")},
                                              {ResultsModel::Date, QStringLiteral("Yesterday 00:00")}};
    for (const auto &[column, text] : widest) {
        const int needed = metrics.horizontalAdvance(text) + 2 * ResultsTable::padding + 2;
        table->setColumnWidth(column, std::max(table->columnWidth(column), needed));
    }
}

void Window::poll() {
    pollPending = false;
    const auto selected = model->entry(table->currentIndex().row());
    const int height = table->rowViewportPosition(table->currentIndex().row());
    if (angry_poll(engine)) {
        model->resultsChanged();
        const int64_t row =
            selected && !fromTop ? angry_find(engine, toText(selected->path), selected->isDir) : -1;
        if (fromTop) {
            table->scrollToTop();
        } else if (row >= 0) {
            // After an update, stay on the same entry at the same height.
            table->selectRow(int(row));
            table->scrollTo(model->index(int(row), 0), QAbstractItemView::PositionAtTop);
            const int rowHeight = table->verticalHeader()->defaultSectionSize();
            QScrollBar *bar = table->verticalScrollBar();
            bar->setValue(int(row) - std::max(height, 0) / rowHeight);
        }
        fromTop = false;
    }
    model->detailsChanged();
    table->viewport()->update();
    refresh();
    showStatus();
    if (angry_closing(engine))
        close();
}

void Window::refresh() {
    const int first = std::max(table->rowAt(0), 0);
    const int count = table->viewport()->height() / table->verticalHeader()->defaultSectionSize() + 2;
    angry_refresh(engine, size_t(first), size_t(count));
}

void Window::search() {
    fromTop = true;
    angry_search(engine, toText(input->text().toUtf8()), by);
    showStatus();
}

void Window::sortBy(int column) {
    fromTop = true;
    angry_choose_column(engine, size_t(column));
    showOrder();
}

void Window::switchSearch() {
    by = (by + 1) % 3;
    showSearchBy();
    search();
}

void Window::showSearchBy() {
    bySign->setVisible(by == 2);
    qobject_cast<ResultsHeader *>(table->horizontalHeader())->setPathSearched(by == 0);
    const QString hints[] = {tr("Search full paths"), tr("Search names"), tr("Regular expression for names")};
    input->setPlaceholderText(hints[by]);
}

void Window::update() {
    angry_update(engine);
    showStatus();
}

void Window::showOrder() {
    // Qt calls it ascending when the arrow points down.
    table->horizontalHeader()->setSortIndicator(
        int(angry_sorted_column(engine)),
        angry_sorted_descending(engine) ? Qt::DescendingOrder : Qt::AscendingOrder);
}

void Window::showStatus() {
    const QString text = toString(angry_status(engine));
    const QString off = toString(angry_notice(engine));
    if (!off.isEmpty())
        notice->setText(off);
    notice->setVisible(!off.isEmpty());
    if (text != status->text()) {
        status->setText(text);
        status->setToolTip(text);
    }
    updateButton->setToolTip(tr("Update (F5)") + '\n' + toString(angry_index_status(engine)));
    const int ended = angry_outcome(engine);
    for (auto &[label, now] : {std::pair(age, toString(angry_index_age(engine))),
                               std::pair(offline, toString(angry_offline(engine)))}) {
        if (label->text() != now)
            label->setText(now);
        // The message on problems needs the room with large text.
        label->setVisible(!now.isEmpty() && ended != 2);
    }
    offline->setToolTip(offline->text());
    if (age->property("lit").toBool() != (ended == 1)) {
        age->setProperty("lit", ended == 1);
        // The style sheet goes by it. Only colors may, as the size stays.
        age->style()->unpolish(age);
        age->style()->polish(age);
    }
    outcome->setVisible(ended == 2);
    const bool updating = angry_updating(engine);
    updateButton->setEnabled(!updating);
    const int pause = updating ? 200 : ended || !off.isEmpty() ? 500 : 2000;
    if (!timer.isActive() || timer.interval() != pause)
        timer.start(pause);
}

void Window::openSettings() {
    auto *dialog = new Settings(engine, this);
    dialog->setAttribute(Qt::WA_DeleteOnClose);
    connect(dialog, &QDialog::finished, this, &Window::showStatus);
    connect(dialog, &Settings::applied, this, &Window::showStatus);
    dialog->open();
}

// Ask the window manager as a taskbar would. A program asking for itself, as Qt
// does, only gets marked as urgent by i3 if it is on another workspace.
static void activateOnX11([[maybe_unused]] WId window) {
#ifdef ANGRY_XCB
    const auto *x11 = qGuiApp->nativeInterface<QNativeInterface::QX11Application>();
    // Without a display there is an interface, but no connection.
    xcb_connection_t *connection = x11 ? x11->connection() : nullptr;
    if (!connection)
        return;
    const auto atom = [connection](const char *name) {
        const auto cookie = xcb_intern_atom(connection, 0, std::strlen(name), name);
        auto *reply = xcb_intern_atom_reply(connection, cookie, nullptr);
        const xcb_atom_t atom = reply ? reply->atom : xcb_atom_t(XCB_ATOM_NONE);
        std::free(reply);
        return atom;
    };
    xcb_client_message_event_t event = {};
    event.response_type = XCB_CLIENT_MESSAGE;
    event.format = 32;
    event.window = window;
    event.type = atom("_NET_ACTIVE_WINDOW");
    event.data.data32[0] = 2;
    auto *tree = xcb_query_tree_reply(connection, xcb_query_tree(connection, window), nullptr);
    if (tree) {
        const uint32_t mask = XCB_EVENT_MASK_SUBSTRUCTURE_REDIRECT | XCB_EVENT_MASK_SUBSTRUCTURE_NOTIFY;
        xcb_send_event(connection, 0, tree->root, mask, reinterpret_cast<const char *>(&event));
        xcb_flush(connection);
    }
    std::free(tree);
#endif
}

void Window::comeForward(const QByteArray &token) {
    // Qt hands it on when it activates a window.
    if (!token.isEmpty())
        qputenv("XDG_ACTIVATION_TOKEN", token);
    setWindowState(windowState() & ~Qt::WindowMinimized);
    show();
    // The settings, if open, as they block this window.
    QWidget *top = QApplication::activeModalWidget();
    if (!top) {
        top = this;
        focusInput();
    }
    top->raise();
    top->activateWindow();
    activateOnX11(top->winId());
}

void Window::focusInput() {
    input->setFocus();
    input->selectAll();
}

void Window::enterTable() {
    if (model->rowCount() == 0)
        return;
    if (!table->currentIndex().isValid())
        table->selectRow(0);
    table->setFocus();
}

bool Window::eventFilter(QObject *watched, QEvent *event) {
    if (watched == input && event->type() == QEvent::KeyPress) {
        // Tab skips the buttons, which have keys of their own.
        const int key = static_cast<QKeyEvent *>(event)->key();
        if (key == Qt::Key_Down || key == Qt::Key_Tab) {
            enterTable();
            return true;
        }
    }
    return QMainWindow::eventFilter(watched, event);
}

void Window::openFile() {
    if (const auto e = model->entry(table->currentIndex().row()))
        angry_open(engine, toText(e->path));
}

void Window::openFolder() {
    if (const auto e = model->entry(table->currentIndex().row()))
        angry_open_folder(engine, toText(e->path));
}

void Window::copyPath() {
    if (const auto e = model->entry(table->currentIndex().row()))
        QApplication::clipboard()->setText(QString::fromUtf8(e->path));
}

void Window::copyFile() {
    if (QMimeData *mime = model->files(table->currentIndex().row()))
        QApplication::clipboard()->setMimeData(mime);
}

void Window::showMenu(const QPoint &at) {
    if (!table->indexAt(at).isValid())
        return;
    QMenu menu(this);
    menu.addAction(tr("Open"), this, &Window::openFile);
    menu.addAction(tr("Open folder"), this, &Window::openFolder);
    menu.addSeparator();
    menu.addAction(tr("Copy path"), this, &Window::copyPath);
    menu.addAction(tr("Copy file"), this, &Window::copyFile);
    menu.exec(table->viewport()->mapToGlobal(at));
}

QString Window::statePath() {
    const QByteArray name = "gui.ini";
    const AngryText path = angry_state_path(engine, toText(name));
    return QFile::decodeName(QByteArray(path.data, qsizetype(path.len)));
}

void Window::remember() {
    const QString path = statePath();
    if (path.isEmpty())
        return;
    QSettings settings(path, QSettings::IniFormat);
    settings.setValue(QStringLiteral("geometry"), saveGeometry());
    settings.setValue(QStringLiteral("order"), toString(angry_order(engine)));
    settings.setValue(QStringLiteral("names"), angry_next_start_by(engine) == 1);
    for (int column : {ResultsModel::Name, ResultsModel::Size, ResultsModel::Date})
        settings.setValue(QStringLiteral("width%1").arg(column), table->columnWidth(column));
}

void Window::restore() {
    const QString path = statePath();
    if (path.isEmpty())
        return;
    const QSettings settings(path, QSettings::IniFormat);
    restoreGeometry(settings.value(QStringLiteral("geometry")).toByteArray());
    const QByteArray order = settings.value(QStringLiteral("order")).toString().toUtf8();
    if (!order.isEmpty())
        angry_set_order(engine, toText(order));
    by = settings.value(QStringLiteral("names")).toBool() ? 1 : 0;
    angry_start_by(engine, by);
    for (int column : {ResultsModel::Name, ResultsModel::Size, ResultsModel::Date}) {
        const int width = settings.value(QStringLiteral("width%1").arg(column)).toInt();
        if (width > 0)
            table->setColumnWidth(column, width);
    }
}

void Window::closeEvent(QCloseEvent *event) {
    remember();
    event->accept();
}
