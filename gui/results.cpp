#include "results.h"

#include "icons.h"
#include "look.h"

#include <QCursor>
#include <QKeyEvent>
#include <QMimeData>
#include <QMouseEvent>
#include <QPainter>
#include <QTextLayout>
#include <QUrl>
#include <algorithm>
#include <limits>

QString toString(AngryText text) {
    return QString::fromUtf8(text.data, qsizetype(text.len));
}

AngryText toText(const QByteArray &bytes) {
    return {bytes.constData(), size_t(bytes.size())};
}

QUrl toUrl(const QByteArray &path) {
    return QUrl::fromEncoded("file://" + path.toPercentEncoding("/"), QUrl::StrictMode);
}

namespace {

// Signs in place of control characters, as show::clean does for the terminal.
QString clean(const char *data, size_t len) {
    QString s = QString::fromUtf8(data, qsizetype(len));
    for (QChar &c : s) {
        if (c == '\n')
            c = QChar(0x21b5);
        else if (c.unicode() < 0x20)
            c = QChar(0x2400 + c.unicode());
        else if (c == QChar(0x7f))
            c = QChar(0x2421);
        else if (c.category() == QChar::Other_Control)
            c = QChar::ReplacementCharacter;
    }
    return s;
}

// The part of the path from start to end, cut where highlights begin and end.
std::vector<Entry::Piece> pieces(const AngryRow &row, size_t start, size_t end) {
    std::vector<Entry::Piece> out;
    const auto add = [&](size_t from, size_t to, bool marked) {
        if (from < to)
            out.push_back({clean(row.path.data + from, to - from), marked});
    };
    size_t at = start;
    for (size_t i = 0; i + 1 < row.marks_len; i += 2) {
        const size_t from = std::max(row.marks[i], at), to = std::min(row.marks[i + 1], end);
        if (from < to) {
            add(at, from, false);
            add(from, to, true);
            at = to;
        }
    }
    add(at, end, false);
    return out;
}

}  // namespace

QString Entry::plain(const std::vector<Piece> &pieces) {
    QString s;
    for (const Piece &p : pieces)
        s += p.text;
    return s;
}

ResultsModel::ResultsModel(Angry *engine, QObject *parent)
    : QAbstractTableModel(parent), engine(engine) {}

void ResultsModel::resultsChanged() {
    beginResetModel();
    cachedRow = -1;
    rows = int(std::min<size_t>(angry_count(engine), std::numeric_limits<int>::max()));
    endResetModel();
}

void ResultsModel::detailsChanged() {
    cachedRow = -1;
}

std::optional<Entry> ResultsModel::entry(int row) const {
    if (row < 0 || row >= rows)
        return {};
    if (row != cachedRow) {
        AngryRow r;
        cached.reset();
        if (angry_row(engine, size_t(row), &r)) {
            const size_t folderEnd = r.name_start > 1 ? r.name_start - 1 : 1;
            cached = Entry{QByteArray(r.path.data, qsizetype(r.path.len)),
                           pieces(r, r.name_start, r.path.len),
                           pieces(r, 0, folderEnd),
                           toString(r.size),
                           toString(r.date),
                           toString(r.exact_date),
                           r.share,
                           r.is_dir,
                           r.offline || r.locked,
                           r.locked};
        }
        cachedRow = row;
    }
    return cached;
}

int ResultsModel::rowCount(const QModelIndex &parent) const {
    return parent.isValid() ? 0 : rows;
}

int ResultsModel::columnCount(const QModelIndex &parent) const {
    return parent.isValid() ? 0 : ColumnCount;
}

QVariant ResultsModel::data(const QModelIndex &index, int role) const {
    if (role == Qt::TextAlignmentRole && index.column() == Size)
        return int(Qt::AlignRight | Qt::AlignVCenter);
    if (role != Qt::DisplayRole && role != Qt::ToolTipRole)
        return {};
    const auto e = entry(index.row());
    if (!e)
        return {};
    if (role == Qt::ToolTipRole && index.column() == Date)
        return e->exactDate;
    if (role == Qt::ToolTipRole)
        return QString((e->locked ? tr("locked: ") : e->offline ? tr("offline: ") : QString()) +
                       clean(e->path.constData(), size_t(e->path.size())));
    switch (index.column()) {
    case Name:
        return Entry::plain(e->name);
    case Path:
        return Entry::plain(e->folder);
    case Size:
        return e->size;
    default:
        return e->date;
    }
}

QVariant ResultsModel::headerData(int section, Qt::Orientation orientation, int role) const {
    if (orientation == Qt::Horizontal && role == Qt::ToolTipRole)
        return tr("Sort (F%1)").arg(section + 1);
    if (orientation != Qt::Horizontal || role != Qt::DisplayRole)
        return {};
    const QString titles[] = {tr("Name"), tr("Path"), tr("Size"), tr("Modified")};
    return section < ColumnCount ? titles[section] : QVariant();
}

Qt::ItemFlags ResultsModel::flags(const QModelIndex &index) const {
    return QAbstractTableModel::flags(index) | Qt::ItemIsDragEnabled;
}

QStringList ResultsModel::mimeTypes() const {
    return {QStringLiteral("text/uri-list")};
}

// Never move: a search tool must not make files disappear.
Qt::DropActions ResultsModel::supportedDragActions() const {
    return Qt::CopyAction;
}

QMimeData *ResultsModel::mimeData(const QModelIndexList &indexes) const {
    return indexes.isEmpty() ? nullptr : files(indexes.first().row());
}

QMimeData *ResultsModel::files(int row) const {
    const auto e = entry(row);
    if (!e)
        return nullptr;
    const QUrl url = toUrl(e->path);
    auto *mime = new QMimeData;
    mime->setUrls({url});
    // What GNOME's and related file managers expect when pasting.
    mime->setData(QStringLiteral("x-special/gnome-copied-files"), "copy\n" + url.toEncoded());
    return mime;
}

ResultsHeader::ResultsHeader(QWidget *parent) : QHeaderView(Qt::Horizontal, parent) {
    setSectionsClickable(true);
    setHighlightSections(false);
    setSortIndicatorShown(true);
}

void ResultsHeader::setPathSearched(bool on) {
    pathSearched = on;
    viewport()->update();
}

bool ResultsHeader::searched(int section) const {
    return section == (pathSearched ? ResultsModel::Path : ResultsModel::Name);
}

QSize ResultsHeader::sectionSizeFromContents(int section) const {
    return {QHeaderView::sectionSizeFromContents(section).width(), fontMetrics().height() + 14};
}

void ResultsHeader::paintEvent(QPaintEvent *event) {
    QPainter painter(viewport());
    painter.fillRect(viewport()->rect(), Look::now().base);
    painter.end();
    QHeaderView::paintEvent(event);
}

void ResultsHeader::paintSection(QPainter *painter, const QRect &rect, int section) const {
    const Look look = Look::now();
    const bool sorted = section == sortIndicatorSection();
    painter->save();
    painter->fillRect(rect, look.base);
    painter->fillRect(QRect(rect.left(), rect.bottom(), rect.width(), 1), look.line);
    painter->setFont(font());
    const bool lit = searched(section);
    painter->setPen(lit ? look.onAccent : sorted ? look.text : look.muted);
    const QString title = model()->headerData(section, Qt::Horizontal).toString();
    const QFontMetrics metrics(font());
    const int wide = metrics.horizontalAdvance(title), arrow = metrics.ascent() / 2, gap = arrow;
    QRect text = rect.adjusted(ResultsTable::padding, 0, -ResultsTable::padding, 0);
    if (section == ResultsModel::Size)
        text.setLeft(std::max(text.left(), text.right() + 1 - wide - (sorted ? gap + arrow : 0)));
    // The searched one is a pill, around the text so that it stays in line with
    // the rows.
    const int around = lit ? ResultsTable::padding * 2 / 3 : 0;
    painter->setRenderHint(QPainter::Antialiasing);
    if (lit) {
        const int high = metrics.height() + 4;
        const int width = std::min(wide + 2 * around, rect.width() - 2);
        const QRect pill(text.left() - around, rect.center().y() - high / 2, width, high);
        const int round = look.style == Look::Soft ? high / 2 : std::min(look.radius, 4);
        painter->save();
        painter->setPen(Qt::NoPen);
        painter->setBrush(look.accent);
        painter->drawRoundedRect(pill, round, round);
        painter->restore();
    }
    painter->drawText(text, Qt::AlignLeft | Qt::AlignVCenter, title);
    const int left = text.left() + wide + around + gap;
    if (sorted && left + arrow <= rect.right()) {
        painter->setPen(QPen(look.text, 1.8, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
        // Down from the biggest, the newest, or Z.
        const qreal way = sortIndicatorOrder() == Qt::DescendingOrder ? 1 : -1;
        const QPointF middle(left + arrow / 2.0, rect.center().y() + 0.5);
        const qreal half = arrow / 2.0;
        painter->drawPolyline(QPolygonF({middle + QPointF(-half, -way * half / 2),
                                         middle + QPointF(0, way * half / 2),
                                         middle + QPointF(half, -way * half / 2)}));
    }
    painter->restore();
}

void ResultsDelegate::paint(QPainter *painter, const QStyleOptionViewItem &option,
                            const QModelIndex &index) const {
    const auto *model = static_cast<const ResultsModel *>(index.model());
    const auto entry = model->entry(index.row());
    if (!entry)
        return;
    const Look look = Look::now();
    const auto *table = qobject_cast<const ResultsTable *>(option.widget);
    const QRect cell = option.rect;
    QRect rect = cell.adjusted(ResultsTable::padding, 0, -ResultsTable::padding, 0);
    const bool selected = option.state & QStyle::State_Selected;

    painter->save();
    painter->setClipRect(cell);
    painter->setRenderHint(QPainter::Antialiasing);
    painter->setFont(option.font);
    // The table itself has filled a selected row to its corners.
    painter->fillRect(cell, look.base);
    if (selected || (table && table->hovered == index.row())) {
        const QColor back = selected ? look.selected : look.hover;
        if (look.style == Look::Soft && table) {
            // One shape for the whole row, of which each cell shows its part.
            const QHeaderView *header = table->horizontalHeader();
            const int left = header->sectionViewportPosition(0);
            painter->setPen(Qt::NoPen);
            painter->setBrush(back);
            painter->drawRoundedRect(QRect(left + 4, cell.top() + 1, header->length() - 8, cell.height() - 2), 8, 8);
        } else {
            painter->fillRect(cell, back);
        }
        if (selected && (look.style == Look::Ember || look.style == Look::Monokai) && index.column() == 0)
            painter->fillRect(QRect(cell.left(), cell.top(), 3, cell.height()), look.accent);
    }
    const bool inverted = selected && look.style == Look::Terminal;
    const QColor strong = entry->offline ? (selected ? look.onSelectedMuted : look.faint)
                          : selected     ? look.onSelected
                                         : look.text;
    const QColor quiet = entry->offline ? strong : selected ? look.onSelectedMuted : look.muted;
    const QColor marked = entry->offline || inverted ? strong : look.mark;

    if (index.column() == ResultsModel::Date) {
        painter->setPen(quiet);
        painter->drawText(rect, Qt::AlignLeft | Qt::AlignVCenter, entry->date);
        painter->restore();
        return;
    }
    if (index.column() == ResultsModel::Size) {
        painter->setPen(entry->offline || inverted ? strong : look.number);
        painter->drawText(rect, Qt::AlignRight | Qt::AlignVCenter, entry->size);
        const qreal bar = rect.width() * entry->share;
        if (bar >= 3) {
            painter->setPen(Qt::NoPen);
            painter->setBrush(entry->offline || inverted ? strong : look.bar);
            const qreal round = look.style == Look::Soft ? 1.5 : 0, below = look.style == Look::Terminal ? 2 : 4;
            painter->drawRoundedRect(QRectF(rect.right() + 1 - bar, rect.bottom() - below, bar, look.style == Look::Terminal ? 2 : 3), round, round);
        }
        painter->restore();
        return;
    }

    if (index.column() == ResultsModel::Name) {
        const int side = option.decorationSize.height();
        const QRect icon(rect.left(), rect.top() + (rect.height() - side) / 2, side, side);
        if (look.tile.isValid()) {
            painter->setPen(Qt::NoPen);
            painter->setBrush(look.tile);
            painter->drawRoundedRect(icon.adjusted(-3, -3, 3, 3), 6, 6);
        }
        iconFor(Entry::plain(entry->name), entry->isDir)
            .paint(painter, icon, Qt::AlignCenter, entry->offline ? QIcon::Disabled : QIcon::Normal);
        rect.setLeft(icon.right() + 1 + ResultsTable::padding * 2 / 3);
    }
    const bool isPath = index.column() == ResultsModel::Path;
    const auto &parts = isPath ? entry->folder : entry->name;
    const QString full = Entry::plain(parts);
    // The end is the telling part of a path, and the beginning that of a name.
    const QString shown = QFontMetrics(option.font)
                              .elidedText(full, isPath ? Qt::ElideLeft : Qt::ElideRight, rect.width());
    const qsizetype shift = isPath ? full.size() - shown.size() : 0;

    QList<QTextLayout::FormatRange> formats;
    qsizetype at = -shift;
    for (const Entry::Piece &p : parts) {
        const qsizetype from = std::max<qsizetype>(at, 0);
        const qsizetype to = std::min<qsizetype>(at + p.text.size(), shown.size());
        if (p.marked && from < to) {
            QTextLayout::FormatRange range;
            range.start = int(from);
            range.length = int(to - from);
            range.format.setForeground(marked);
            range.format.setFontUnderline(look.style == Look::Terminal);
            formats.append(range);
        }
        at += p.text.size();
    }
    QTextLayout layout(shown, option.font);
    QTextOption oneLine;
    oneLine.setWrapMode(QTextOption::NoWrap);
    layout.setTextOption(oneLine);
    layout.setFormats(formats);
    layout.beginLayout();
    QTextLine line = layout.createLine();
    layout.endLayout();
    if (line.isValid()) {
        const QPointF place(rect.left(), rect.top() + (rect.height() - line.height()) / 2);
        painter->setPen(Qt::NoPen);
        painter->setBrush(look.markBack.isValid() ? QBrush(look.markBack) : QBrush());
        for (const auto &range : formats) {
            const qreal a = line.cursorToX(range.start), b = line.cursorToX(range.start + range.length);
            painter->drawRoundedRect(QRectF(place.x() + std::min(a, b), place.y(), std::abs(b - a), line.height()), 3, 3);
        }
        painter->setPen(isPath ? quiet : strong);
        layout.draw(painter, place);
    }
    painter->restore();
}

ResultsTable::ResultsTable(QWidget *parent) : QTableView(parent) {
    setItemDelegate(new ResultsDelegate(this));
    setHorizontalHeader(new ResultsHeader(this));
    setFrameShape(NoFrame);
    setMouseTracking(true);
    setSelectionBehavior(SelectRows);
    setSelectionMode(SingleSelection);
    setEditTriggers(NoEditTriggers);
    setShowGrid(false);
    setWordWrap(false);
    setTabKeyNavigation(false);
    setDragEnabled(true);
    setDragDropMode(DragOnly);
    setHorizontalScrollMode(ScrollPerPixel);
    verticalHeader()->hide();
    // One height for all, or Qt would have to look at every row.
    verticalHeader()->setSectionResizeMode(QHeaderView::Fixed);
    verticalHeader()->setMinimumSectionSize(8);
    fitRows();
}

void ResultsTable::keyPressEvent(QKeyEvent *event) {
    const bool control = event->modifiers() & (Qt::ControlModifier | Qt::AltModifier | Qt::MetaModifier);
    if (event->key() == Qt::Key_Return || event->key() == Qt::Key_Enter) {
        event->modifiers() & Qt::ShiftModifier ? emit folderRequested() : emit openRequested();
    } else if (event->matches(QKeySequence::Copy)) {
        emit copyRequested();
    } else if (event->key() == Qt::Key_Up && !control && currentIndex().row() <= 0) {
        emit left();
    } else if (!control && !event->text().isEmpty() && event->text().at(0).isPrint()) {
        emit typed(event->text());
    } else {
        QTableView::keyPressEvent(event);
    }
}

// Tab and Shift+Tab.
bool ResultsTable::focusNextPrevChild(bool) {
    emit left();
    return true;
}

void ResultsTable::fitRows() {
    const int text = fontMetrics().height(), icon = std::max(text, 16);
    // Larger than the text, or the kinds would be hard to tell apart.
    setIconSize(QSize(icon + 3, icon + 3));
    verticalHeader()->setDefaultSectionSize(icon + Look::now().rowSpace);
}

void ResultsTable::hover(int row) {
    if (row != hovered) {
        hovered = row;
        viewport()->update();
    }
}

void ResultsTable::mouseMoveEvent(QMouseEvent *event) {
    hover(rowAt(event->position().toPoint().y()));
    QTableView::mouseMoveEvent(event);
}

void ResultsTable::leaveEvent(QEvent *event) {
    hover(-1);
    QTableView::leaveEvent(event);
}

void ResultsTable::scrollContentsBy(int dx, int dy) {
    QTableView::scrollContentsBy(dx, dy);
    if (hovered >= 0)
        hover(rowAt(viewport()->mapFromGlobal(QCursor::pos()).y()));
}

void ResultsTable::changeEvent(QEvent *event) {
    QTableView::changeEvent(event);
    if (event->type() == QEvent::FontChange || event->type() == QEvent::StyleChange)
        fitRows();
}
