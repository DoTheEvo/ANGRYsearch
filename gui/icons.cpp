#include "icons.h"

#include <QHash>
#include <QIconEngine>
#include <QMimeDatabase>
#include <QPainter>
#include <QPainterPath>

namespace {

QPainterPath lines(std::initializer_list<QPointF> points) {
    QPainterPath path(*points.begin());
    for (const QPointF *p = points.begin() + 1; p != points.end(); ++p)
        path.lineTo(*p);
    return path;
}

QPainterPath closed(std::initializer_list<QPointF> points) {
    QPainterPath path = lines(points);
    path.closeSubpath();
    return path;
}

QPainterPath gear(qreal body, qreal teeth, qreal width) {
    QPainterPath path;
    path.addEllipse(QPointF(0, 0), body, body);
    for (int tooth = 0; tooth < 8; ++tooth) {
        QPainterPath one;
        one.addRect(QRectF(-width / 2, -teeth, width, teeth - body + 2));
        path = path.united(QTransform().rotate(45 * tooth).map(one));
    }
    return path;
}

// On a square of 24 by 24.
void draw(QPainter &p, Glyph glyph, const QColor &color) {
    // What is drawn on the solid shapes.
    const QColor detail = qGray(color.rgb()) > 140 ? QColor(0x26, 0x23, 0x26) : QColor(Qt::white);
    const auto stroke = [&](const QColor &c, qreal width) {
        p.setPen(QPen(c, width, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
        p.setBrush(Qt::NoBrush);
    };
    // The darker edge keeps it visible on a background of a similar color.
    const auto solid = [&](const QColor &c) {
        p.setPen(QPen(color.darker(135), 1, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
        p.setBrush(c);
    };
    const auto page = [&] {
        solid(color);
        p.drawPath(closed({{14, 2}, {4, 2}, {4, 22}, {20, 22}, {20, 8}}));
        p.setBrush(color.darker(135));
        p.drawPath(closed({{14, 2}, {14, 8}, {20, 8}}));
    };
    p.setRenderHint(QPainter::Antialiasing);
    stroke(color, 1.8);
    switch (glyph) {
    case Glyph::Folder:
        solid(color.darker(118));
        p.drawPath(closed({{2, 4}, {9, 4}, {11.5, 7}, {22, 7}, {22, 20}, {2, 20}}));
        solid(color);
        p.drawRoundedRect(QRectF(2, 9.5, 20, 10.5), 1.5, 1.5);
        break;
    case Glyph::Video:
        solid(color);
        p.drawRoundedRect(QRectF(1.5, 4, 21, 16), 3, 3);
        p.setPen(Qt::NoPen);
        p.setBrush(detail);
        p.drawPath(closed({{9, 7.5}, {16.5, 12}, {9, 16.5}}));
        break;
    case Glyph::Audio:
        stroke(color, 2.6);
        p.drawPath(lines({{9.5, 17.5}, {9.5, 5}, {20.5, 3}, {20.5, 15.5}}));
        p.setBrush(color);
        p.drawEllipse(QPointF(6.3, 17.8), 2.8, 2.4);
        p.drawEllipse(QPointF(17.3, 15.8), 2.8, 2.4);
        break;
    case Glyph::Image:
        solid(color);
        p.drawRoundedRect(QRectF(2, 3, 20, 18), 2.5, 2.5);
        p.setPen(Qt::NoPen);
        p.setBrush(detail);
        p.drawEllipse(QPointF(8, 8.5), 2.2, 2.2);
        p.drawPath(closed({{4.5, 18.5}, {9.5, 13}, {12, 15.5}, {15.5, 10.5}, {19.5, 18.5}}));
        break;
    case Glyph::Text:
        page();
        stroke(detail, 1.8);
        for (const qreal y : {12.0, 15.2, 18.4})
            p.drawLine(QPointF(8, y), QPointF(16, y));
        break;
    case Glyph::Sheet:
        solid(color);
        p.drawRoundedRect(QRectF(2, 3, 20, 18), 2, 2);
        stroke(detail, 1.6);
        p.drawLine(QPointF(5, 9), QPointF(19, 9));
        p.drawLine(QPointF(5, 14.5), QPointF(19, 14.5));
        p.drawLine(QPointF(10, 6), QPointF(10, 18.5));
        break;
    case Glyph::Archive:
        solid(color);
        p.drawRect(QRectF(3.5, 9, 17, 12));
        solid(color.darker(118));
        p.drawRoundedRect(QRectF(2, 3.5, 20, 5.5), 1, 1);
        stroke(detail, 2.2);
        p.drawLine(QPointF(9.5, 13), QPointF(14.5, 13));
        break;
    case Glyph::Disc:
        solid(color);
        p.drawEllipse(QPointF(12, 12), 10, 10);
        p.setPen(Qt::NoPen);
        p.setBrush(detail);
        p.drawEllipse(QPointF(12, 12), 3.2, 3.2);
        break;
    case Glyph::Code:
        solid(color);
        p.drawRoundedRect(QRectF(1.5, 3, 21, 18), 3, 3);
        stroke(detail, 2.2);
        p.drawPath(lines({{9, 8}, {5.5, 12}, {9, 16}}));
        p.drawPath(lines({{15, 8}, {18.5, 12}, {15, 16}}));
        break;
    case Glyph::Program:
        p.translate(12, 12);
        solid(color);
        p.drawPath(gear(7.8, 10.8, 4.4));
        p.setPen(Qt::NoPen);
        p.setBrush(detail);
        p.drawEllipse(QPointF(0, 0), 3.2, 3.2);
        break;
    case Glyph::File:
        page();
        break;
    case Glyph::Search:
        p.drawEllipse(QPointF(10, 10), 6.5, 6.5);
        p.drawLine(QPointF(14.8, 14.8), QPointF(20.5, 20.5));
        break;
    case Glyph::Prompt:
        p.setBrush(Qt::NoBrush);
        p.drawPath(lines({{8, 5}, {15, 12}, {8, 19}}));
        break;
    case Glyph::Refresh:
        p.setBrush(Qt::NoBrush);
        p.drawArc(QRectF(4, 4, 16, 16), 20 * 16, 300 * 16);
        p.drawPath(lines({{20.5, 4}, {20, 9.3}, {14.8, 8.8}}));
        break;
    case Glyph::Gear:
        p.translate(12, 12);
        p.drawPath(gear(6.8, 9.6, 3.4));
        p.drawEllipse(QPointF(0, 0), 2.8, 2.8);
        break;
    }
}

class GlyphEngine : public QIconEngine {
public:
    GlyphEngine(Glyph shape, const QColor &color) : shape(shape), color(color) {}

    void paint(QPainter *painter, const QRect &rect, QIcon::Mode mode, QIcon::State) override {
        painter->save();
        if (mode == QIcon::Disabled)
            painter->setOpacity(painter->opacity() * 0.4);
        const qreal side = std::min(rect.width(), rect.height());
        painter->translate(QRectF(rect).center() - QPointF(side, side) / 2);
        painter->scale(side / 24, side / 24);
        draw(*painter, shape, color);
        painter->restore();
    }

    QPixmap pixmap(const QSize &size, QIcon::Mode mode, QIcon::State state) override {
        QPixmap pixmap(size);
        pixmap.fill(Qt::transparent);
        QPainter painter(&pixmap);
        paint(&painter, QRect(QPoint(), size), mode, state);
        return pixmap;
    }

    QIconEngine *clone() const override { return new GlyphEngine(*this); }

private:
    Glyph shape;
    QColor color;
};

IconColors colors = IconColors::Usual;
QHash<QString, QIcon> known;

QIcon iconOf(const QString &mime) {
    // Usual, then those of Monokai Pro, dark and light.
    using Colors = QRgb[3];
    static constexpr Colors folder = {0xf0a830, 0xffd866, 0xcc7a0a}, video = {0x9b6dff, 0xab9df2, 0x7058be},
                            audio = {0xec4fae, 0xff6188, 0xe14775}, image = {0x18b0a4, 0x78dce8, 0x1c8ca8},
                            pdf = {0xe5443c, 0xff6188, 0xe14775}, document = {0x3f86f5, 0x78dce8, 0x1c8ca8},
                            sheet = {0x2c9a5e, 0xa9dc76, 0x269d69}, archive = {0xa9713c, 0xfc9867, 0xe16032},
                            code = {0x6cb52d, 0xa9dc76, 0x269d69}, program = {0xf26a2e, 0xfc9867, 0xe16032},
                            text = {0x7c93ab, 0xc1c0c0, 0x706b6e}, other = {0x909090, 0x939293, 0xa59fa0};
    static constexpr struct {
        const char *part;
        Glyph shape;
        const Colors &colors;
    } kinds[] = {
        {"inode/directory", Glyph::Folder, folder},
        {"video/", Glyph::Video, video},
        {"audio/", Glyph::Audio, audio},
        {"image/", Glyph::Image, image},
        // The order matters, as some names speak of zip, xml or document too.
        {"pdf", Glyph::Text, pdf},
        {"spreadsheet", Glyph::Sheet, sheet},
        {"ms-excel", Glyph::Sheet, sheet},
        {"csv", Glyph::Sheet, sheet},
        {"document", Glyph::Text, document},
        {"presentation", Glyph::Text, document},
        {"powerpoint", Glyph::Text, document},
        {"msword", Glyph::Text, document},
        {"epub", Glyph::Text, document},
        {"mobipocket", Glyph::Text, document},
        {"executable", Glyph::Program, program},
        {"sharedlib", Glyph::Program, program},
        {"msdownload", Glyph::Program, program},
        {"dosexec", Glyph::Program, program},
        {"x-msi", Glyph::Program, program},
        {"appimage", Glyph::Program, program},
        {"java-archive", Glyph::Program, program},
        {"android.package", Glyph::Program, program},
        {"debian.binary", Glyph::Program, program},
        {"x-rpm", Glyph::Program, program},
        {"cd-image", Glyph::Disc, archive},
        {"iso9660", Glyph::Disc, archive},
        {"vnd.efi", Glyph::Disc, archive},
        {"disk", Glyph::Disc, archive},
        {"zip", Glyph::Archive, archive},
        {"compress", Glyph::Archive, archive},
        {"x-tar", Glyph::Archive, archive},
        {"vnd.rar", Glyph::Archive, archive},
        {"text/x-", Glyph::Code, code},
        {"script", Glyph::Code, code},
        {"json", Glyph::Code, code},
        {"xml", Glyph::Code, code},
        {"yaml", Glyph::Code, code},
        {"toml", Glyph::Code, code},
        {"text/", Glyph::Text, text},
    };
    for (const auto &kind : kinds)
        if (mime.contains(QLatin1String(kind.part)))
            return glyph(kind.shape, QColor(kind.colors[int(colors)]));
    return glyph(Glyph::File, QColor(other[int(colors)]));
}

}  // namespace

QIcon glyph(Glyph shape, const QColor &color) {
    return QIcon(new GlyphEngine(shape, color));
}

void useIconColors(IconColors wanted) {
    if (wanted != colors)
        known.clear();
    colors = wanted;
}

QIcon iconFor(const QString &name, bool isDir) {
    static const QMimeDatabase database;
    QString kind = QStringLiteral("inode/directory");
    if (!isDir) {
        // Not mimeTypeForFile, which looks whether there is such a file.
        const QList<QMimeType> fitting = database.mimeTypesForFileName(name);
        kind = fitting.isEmpty() ? QString() : fitting.first().name();
    }
    auto found = known.constFind(kind);
    if (found == known.constEnd())
        found = known.insert(kind, iconOf(kind));
    return *found;
}
