#include "look.h"

#include "icons.h"

#include <QApplication>
#include <QFont>
#include <QFontDatabase>
#include <QFontMetrics>
#include <QPainter>
#include <QPalette>
#include <QProxyStyle>
#include <QStyleFactory>
#include <QStyleOption>
#include <QWidget>
#include <algorithm>
#include <cmath>

namespace {

QColor mix(const QColor &a, const QColor &b, float share) {
    const auto part = [share](float x, float y) { return x + (y - x) * share; };
    return QColor::fromRgbF(part(a.redF(), b.redF()), part(a.greenF(), b.greenF()), part(a.blueF(), b.blueF()));
}

Look::Style currentStyle = Look::Ember;

// How far apart two colors are, from 1 to 21, as WCAG defines it.
double contrast(const QColor &a, const QColor &b) {
    const auto light = [](const QColor &c) {
        const auto part = [](double v) { return v <= 0.04045 ? v / 12.92 : std::pow((v + 0.055) / 1.055, 2.4); };
        return 0.2126 * part(c.redF()) + 0.7152 * part(c.greenF()) + 0.0722 * part(c.blueF());
    };
    const double x = light(a), y = light(b);
    return (std::max(x, y) + 0.05) / (std::min(x, y) + 0.05);
}

// The desktop's highlight color is made to be behind text, not to be text.
QColor readable(QColor color, const QColor &on, const QColor &text) {
    for (int i = 0; i < 8 && contrast(color, on) < 4.5; ++i)
        color = mix(color, text, 0.2f);
    return color;
}

// The parts a style sheet can only change by losing their arrows and ticks.
class FlatStyle : public QProxyStyle {
public:
    FlatStyle() : QProxyStyle(QStringLiteral("Fusion")) {}

    void drawPrimitive(PrimitiveElement element, const QStyleOption *option, QPainter *painter,
                       const QWidget *widget) const override {
        if (element != PE_IndicatorCheckBox)
            return QProxyStyle::drawPrimitive(element, option, painter, widget);
        const bool on = option->state & State_On;
        painter->save();
        frame(painter, option, option->rect, std::min(Look::now().radius, 4), on);
        if (on) {
            const QRectF r = option->rect;
            const auto at = [&r](qreal x, qreal y) {
                return QPointF(r.left() + x * r.width(), r.top() + y * r.height());
            };
            painter->setPen(pen(option->palette.color(QPalette::HighlightedText)));
            painter->drawPolyline(QPolygonF({at(0.26, 0.52), at(0.44, 0.7), at(0.75, 0.33)}));
        }
        painter->restore();
    }

    void drawComplexControl(ComplexControl control, const QStyleOptionComplex *option, QPainter *painter,
                            const QWidget *widget) const override {
        if (control != CC_ComboBox && control != CC_SpinBox)
            return QProxyStyle::drawComplexControl(control, option, painter, widget);
        painter->save();
        frame(painter, option, option->rect, Look::now().radius, false);
        painter->setPen(pen(option->palette.color(QPalette::Text)));
        const auto arrow = [&](SubControl part, int way) {
            const QPointF c = QRectF(subControlRect(control, option, part, widget)).center();
            painter->drawPolyline(QPolygonF({c + QPointF(-3, -1.5 * way), c + QPointF(0, 1.5 * way), c + QPointF(3, -1.5 * way)}));
        };
        if (control == CC_ComboBox) {
            arrow(SC_ComboBoxArrow, 1);
        } else {
            arrow(SC_SpinBoxUp, -1);
            arrow(SC_SpinBoxDown, 1);
        }
        painter->restore();
    }

private:
    static QPen pen(const QColor &color) {
        return QPen(color, 1.6, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin);
    }

    static void frame(QPainter *painter, const QStyleOption *option, const QRect &rect, qreal radius, bool filled) {
        const Look look = Look::now();
        painter->setRenderHint(QPainter::Antialiasing);
        painter->setPen(filled || option->state & State_HasFocus ? look.accent : look.edge);
        painter->setBrush(filled ? look.accent : look.base);
        painter->drawRoundedRect(QRectF(rect).adjusted(0.5, 0.5, -0.5, -0.5), radius, radius);
    }
};

void applyTheme(int theme) {
    static const QString desktopStyle = QApplication::style()->name();
    static bool changed = false;
    const bool monokai = currentStyle == Look::Monokai && theme != 0;
    useIconColors(!monokai ? IconColors::Usual : theme == 1 ? IconColors::MonokaiDark : IconColors::MonokaiLight);
    if (theme == 0) {
        if (changed) {
            QApplication::setStyle(QStyleFactory::create(desktopStyle));
            QApplication::setPalette(QPalette());
        }
        changed = false;
        return;
    }
    changed = true;
    const bool dark = theme == 1;
    QApplication::setStyle(new FlatStyle);
    static constexpr struct {
        QRgb window, button, base, text, faint, accent, onAccent;
    } palettes[4][2] = {
        // Light and dark of each style.
        {{0xf7f2ee, 0xffffff, 0xfffdfb, 0x2a211b, 0x8a7d73, 0xc2500a, 0xffffff},
         {0x1f1a17, 0x2a231e, 0x171412, 0xefe8e2, 0x857a71, 0xff7a2f, 0x1a0e06}},
        {{0xf5f4fb, 0xffffff, 0xffffff, 0x23212e, 0x85829a, 0x6a4fe0, 0xffffff},
         {0x20242f, 0x2b2f40, 0x191c26, 0xe8e9f2, 0x7d8297, 0xa996ff, 0x231a4d}},
        {{0xf2e5bc, 0xfbf1c7, 0xfbf1c7, 0x3c3836, 0x928374, 0x39704e, 0xfbf1c7},
         {0x282828, 0x32302f, 0x1d2021, 0xebdbb2, 0x928374, 0x8ec07c, 0x1d2021}},
        // The colors of Monokai Pro.
        {{0xede7e5, 0xfaf4f2, 0xfaf4f2, 0x29242a, 0x8a8486, 0xcc7a0a, 0x29242a},
         {0x221f22, 0x403e41, 0x2d2a2e, 0xfcfcfa, 0x8c8a8d, 0xffd866, 0x2d2a2e}},
    };
    const auto &c = palettes[currentStyle][dark];
    const QColor window(c.window), base(c.base), text(c.text), faint(c.faint);
    QPalette p(window);
    p.setColor(QPalette::Window, window);
    p.setColor(QPalette::Button, QColor(c.button));
    p.setColor(QPalette::Base, base);
    p.setColor(QPalette::AlternateBase, window);
    p.setColor(QPalette::ToolTipBase, window);
    for (auto role : {QPalette::WindowText, QPalette::Text, QPalette::ButtonText, QPalette::ToolTipText}) {
        p.setColor(role, text);
        p.setColor(QPalette::Disabled, role, faint);
    }
    p.setColor(QPalette::PlaceholderText, faint);
    p.setColor(QPalette::Highlight, QColor(c.accent));
    p.setColor(QPalette::HighlightedText, QColor(c.onAccent));
    QApplication::setPalette(p);
}

}  // namespace

Look Look::now() {
    const QPalette p = QApplication::palette();
    Look l;
    l.base = p.color(QPalette::Active, QPalette::Base);
    l.text = p.color(QPalette::Active, QPalette::Text);
    l.accent = p.color(QPalette::Active, QPalette::Highlight);
    l.dark = l.base.lightnessF() < l.text.lightnessF();
    l.muted = mix(l.text, l.base, 0.35f);
    l.faint = mix(l.text, l.base, 0.6f);
    l.line = mix(l.base, l.text, 0.12f);
    l.edge = mix(l.base, l.text, 0.24f);
    l.hover = mix(l.base, l.text, 0.05f);
    l.onAccent = p.color(QPalette::Active, QPalette::HighlightedText);
    l.tint = mix(l.base, l.accent, l.dark ? 0.16f : 0.1f);
    l.selected = l.tint;
    l.onSelected = l.text;
    l.onSelectedMuted = l.muted;
    l.number = l.text;
    l.bar = l.accent;
    l.style = currentStyle;
    switch (l.style) {
    case Ember:
        l.radius = 4;
        l.rowSpace = 14;
        l.mark = readable(l.accent, l.selected, l.text);
        break;
    case Soft:
        l.radius = 10;
        l.rowSpace = 18;
        l.selected = mix(l.base, l.accent, l.dark ? 0.2f : 0.14f);
        l.mark = l.text;
        l.markBack = mix(l.base, l.accent, l.dark ? 0.42f : 0.3f);
        l.tile = mix(l.base, l.text, l.dark ? 0.1f : 0.06f);
        break;
    case Terminal:
        l.radius = 0;
        l.rowSpace = 8;
        // Inverted, as in a terminal.
        l.selected = mix(l.text, l.base, 0.1f);
        l.onSelected = l.base;
        l.onSelectedMuted = mix(l.base, l.text, 0.2f);
        l.mark = readable(QColor(l.dark ? 0xfabd2f : 0xa04b00), l.base, l.text);
        break;
    case Monokai:
        l.radius = 4;
        l.rowSpace = 12;
        l.selected = mix(l.base, l.text, 0.13f);
        l.mark = readable(l.accent, l.selected, l.text);
        // Numbers are purple in Monokai.
        if (l.base == QColor(0x2d2a2e) || l.base == QColor(0xfaf4f2))
            l.number = l.bar = QColor(l.dark ? 0xab9df2 : 0x7058be);
        break;
    }
    return l;
}

// Only what the window has is styled. Combo and spin boxes would lose their
// arrows, so they stay as the style draws them.
QString Look::styleSheet() const {
    QString css = QStringLiteral(R"(
        QMainWindow, #top, QStatusBar { background: @base; }
        #top { border-bottom: 1px solid @line; }
        #search { background: transparent; border: none; padding: 4px 0; color: @text; }
        #by { background: #ff6a00; color: #000000; border-radius: @small; padding: 2px 8px; }
        ResultsTable { background: @base; border: none; }
        QStatusBar { border-top: 1px solid @line; }
        QStatusBar::item { border: none; }
        #status, #notice, #offline { color: @muted; padding: 5px 7px; }
        #age { color: @muted; border-radius: @pill; margin: 3px 5px 3px 0; padding: 0.12em 0.55em; }
        #age[lit="true"] { background: @accent; color: @onaccent; }
        #state { color: @bad; }
        #state[on="true"] { color: @good; }
        #outcome { background: @bad; color: @onbad; border-radius: @pill; margin: 3px 0 3px 7px; padding: 0.12em 0.55em; font-weight: bold; }
        #heading { color: @title; font-weight: bold; }
        #top QToolButton { background: transparent; border: 1px solid transparent; border-radius: @radius; padding: 6px; }
        #top QToolButton:hover { background: @line; }
        #top QToolButton:focus { border-color: @accent; }
@own        QPushButton { background: @base; color: @text; border: 1px solid @edge; border-radius: @radius; padding: 5px 14px; }
        QPushButton:hover { background: @hover; }
        QPushButton:pressed { background: @line; }
        QPushButton:focus { border-color: @accent; }
        QPushButton:disabled { color: @faint; border-color: @line; }
        QPushButton:default, #apply { background: @accent; color: @onaccent; border-color: @accent; }
        QDialog QLineEdit, QDialog QPlainTextEdit {
            background: @base; border: 1px solid @edge; border-radius: @radius; padding: 4px 6px; }
        QDialog QLineEdit:focus, QDialog QPlainTextEdit:focus { border-color: @accent; }
        QDialog QPlainTextEdit:disabled { color: @faint; border-color: @line; }
        QDialog QSpinBox QLineEdit, QDialog QComboBox QLineEdit { background: transparent; border: none; padding: 0; }
        QMenu { background: @base; color: @text; border: 1px solid @edge; padding: 4px; }
        QMenu::item { padding: 6px 24px 6px 12px; border-radius: @small; }
        QMenu::item:selected { background: @tint; }
        QMenu::separator { height: 1px; background: @line; margin: 4px 8px; }
        QAbstractScrollArea::corner { background: transparent; border: none; }
        QScrollBar { background: transparent; border: none; margin: 0; }
        QScrollBar:vertical { width: 12px; }
        QScrollBar:horizontal { height: 12px; }
        QScrollBar::handle { background: @edge; border-radius: @small; margin: 2px; }
        QScrollBar::handle:vertical { min-height: 32px; }
        QScrollBar::handle:horizontal { min-width: 32px; }
        QScrollBar::handle:hover { background: @faint; }
        QScrollBar::add-line, QScrollBar::sub-line { width: 0; height: 0; }
        QScrollBar::add-page, QScrollBar::sub-page { background: none; }
    )");
    static const char *const own[] = {
        R"(
        #top QToolButton#filter { color: @muted; border: 1px solid @line; padding: 3px 10px; }
        #top QToolButton#filter:hover { background: @hover; }
        #top QToolButton#filter:checked { background: @accent; border-color: @accent; color: @onaccent; }
        #top QToolButton#filter:focus { border-color: @text; }
    )",
        R"(
        #field { background: @tile; border-radius: @radius; }
        #top QToolButton#filter { background: @tile; color: @muted; border-radius: @round; padding: 4px 12px; }
        #top QToolButton#filter:hover { background: @line; }
        #top QToolButton#filter:checked { background: @accent; color: @onaccent; }
        #top QToolButton#filter:focus { border-color: @text; }
    )",
        R"(
        #top QToolButton#filter { color: @muted; border: none; border-bottom: 2px solid transparent; padding: 3px 2px; }
        #top QToolButton#filter:hover { background: transparent; color: @text; }
        #top QToolButton#filter:checked { color: @accent; border-bottom-color: @accent; }
        #top QToolButton#filter:focus { border-bottom-color: @text; }
    )",
        R"(
        #top QToolButton#filter { background: @line; color: @muted; padding: 3px 10px; }
        #top QToolButton#filter:hover { color: @text; }
        #top QToolButton#filter:checked { background: @accent; color: @onaccent; }
        #top QToolButton#filter:focus { border-color: @text; }
    )"};
    css.replace(QLatin1String("@own"), QLatin1String(own[style]));
    // Anything more than half the height would not be round at all.
    const int round = (QFontMetrics(QApplication::font()).height() + 8) / 2;
    const std::pair<const char *, int> sizes[] = {
        {"@radius", radius}, {"@small", std::min(radius, 4)}, {"@round", round}, {"@pill", radius ? 9 : 0}};
    for (const auto &[name, size] : sizes)
        css.replace(QLatin1String(name), QString::number(size) + QStringLiteral("px"));
    // A red that goes with the style, light and dark. The accent is for good news.
    static constexpr QRgb reds[4][2] = {
        {0xb3261e, 0xff8a80}, {0xb8325a, 0xff8fa8}, {0x9d0006, 0xfb6a5c}, {0xc9305f, 0xff6188}};
    // The longer names first, as one may begin with another.
    const std::pair<const char *, QColor> colors[] = {
        {"@onaccent", onAccent}, {"@accent", accent}, {"@muted", muted}, {"@faint", faint},
        {"@hover", hover},       {"@base", base},     {"@text", text},   {"@line", line},
        {"@edge", edge},         {"@tint", tint},     {"@tile", tile},
        {"@title", readable(accent, base, text)}, {"@good", readable(QColor(dark ? 0x8fce6b : 0x2e7d32), base, text)},
        {"@bad", QColor(reds[style][dark])}, {"@onbad", QColor(dark ? 0x141414 : 0xffffff)},
    };
    for (const auto &[name, color] : colors)
        css.replace(QLatin1String(name), color.name());
    return css;
}

LookChange *LookChange::instance() {
    static LookChange change;
    return &change;
}

void applyLook(int style, int theme, int textSize) {
    static const QFont desktopFont = QApplication::font();
    emit LookChange::instance()->begins();
    currentStyle = Look::Style(std::clamp(style, 0, 3));
    applyTheme(theme);
    QFont font = desktopFont;
    if (currentStyle == Look::Terminal)
        font.setFamilies(QFontDatabase::systemFont(QFontDatabase::FixedFont).families());
    if (textSize > 0)
        font.setPointSize(textSize);
    if (font != QApplication::font())
        QApplication::setFont(font);
    // Qt tells the windows later, when their style sheets are back already.
    for (QWidget *window : QApplication::topLevelWidgets())
        window->setFont(font);
    emit LookChange::instance()->done();
}
