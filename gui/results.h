// The results table: what it shows, how rows are drawn, and its keys.
#pragma once

#include "angry.h"

#include <QAbstractTableModel>
#include <QStyledItemDelegate>
#include <QHeaderView>
#include <QTableView>
#include <optional>
#include <vector>

QString toString(AngryText text);
AngryText toText(const QByteArray &bytes);
// Works for names that are not valid UTF-8 too.
QUrl toUrl(const QByteArray &path);

struct Entry {
    // A stretch of text, highlighted or not.
    struct Piece {
        QString text;
        bool marked;
    };
    QByteArray path;
    std::vector<Piece> name, folder;
    QString size, date, exactDate;
    float share;
    // Not within reach, and which of the reasons it is.
    bool isDir, offline, locked;

    static QString plain(const std::vector<Piece> &pieces);
};

class ResultsModel : public QAbstractTableModel {
    Q_OBJECT

public:
    enum Column { Name, Path, Size, Date, ColumnCount };

    // The engine must outlive the model.
    explicit ResultsModel(Angry *engine, QObject *parent);

    void resultsChanged();
    void detailsChanged();
    std::optional<Entry> entry(int row) const;
    QMimeData *files(int row) const;

    int rowCount(const QModelIndex &parent = {}) const override;
    int columnCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QVariant headerData(int section, Qt::Orientation orientation, int role) const override;
    Qt::ItemFlags flags(const QModelIndex &index) const override;
    QMimeData *mimeData(const QModelIndexList &indexes) const override;
    QStringList mimeTypes() const override;
    Qt::DropActions supportedDragActions() const override;

private:
    Angry *engine;
    int rows = 0;
    // The row last asked for, as every row is asked for once per column.
    mutable int cachedRow = -1;
    mutable std::optional<Entry> cached;
};

// Titles and an arrow, without the buttons a style would draw.
class ResultsHeader : public QHeaderView {
    Q_OBJECT

public:
    explicit ResultsHeader(QWidget *parent);
    // Whether full paths are searched, or only names.
    void setPathSearched(bool on);
    bool searched(int section) const;

protected:
    void paintSection(QPainter *painter, const QRect &rect, int section) const override;
    void paintEvent(QPaintEvent *event) override;
    QSize sectionSizeFromContents(int section) const override;

private:
    bool pathSearched = true;
};

class ResultsDelegate : public QStyledItemDelegate {
    Q_OBJECT

public:
    using QStyledItemDelegate::QStyledItemDelegate;
    void paint(QPainter *painter, const QStyleOptionViewItem &option,
               const QModelIndex &index) const override;
};

class ResultsTable : public QTableView {
    Q_OBJECT

public:
    explicit ResultsTable(QWidget *parent = nullptr);
    // Qt would look through all results for a typed letter.
    void keyboardSearch(const QString &) override {}

    // Under the mouse, or -1.
    int hovered = -1;
    void fitRows();
    // Space left and right of the text in a cell.
    static constexpr int padding = 12;

signals:
    void openRequested();
    void folderRequested();
    void copyRequested();
    void typed(const QString &text);
    // Back to the search box.
    void left();

protected:
    void keyPressEvent(QKeyEvent *event) override;
    bool focusNextPrevChild(bool next) override;
    void changeEvent(QEvent *event) override;
    void mouseMoveEvent(QMouseEvent *event) override;
    void leaveEvent(QEvent *event) override;
    void scrollContentsBy(int dx, int dy) override;

private:
    void hover(int row);
};
