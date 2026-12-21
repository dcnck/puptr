//! Отрисовка вкладок, модальных окон и декоративной панели TUI.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap,
};

use puptr_core::config;

use crate::App;
use crate::fields::{FIELDS, Field, Kind, Tab, connection, models_word};
use crate::hotkeys;
use crate::wizard::{ModelsState, Wizard, WizardStep};

/// Цвета статусов комбинаций.
pub(crate) const STATUS_FREE: Color = Color::Indexed(114);
pub(crate) const STATUS_BUSY: Color = Color::Indexed(174);
pub(crate) const STATUS_WARN: Color = Color::Indexed(214);

impl App {
    /// Список полей вкладки: подписи, значения и разделы.
    pub(crate) fn draw_fields(
        &self,
        frame: &mut Frame,
        area: Rect,
        fields: &[Field],
        selected: usize,
        title: &str,
    ) {
        let mut items: Vec<ListItem> = Vec::new();
        let mut last_section = "";
        let mut selected_row = 0usize;
        for (index, field) in fields.iter().enumerate() {
            if field.section() != last_section {
                last_section = field.section();
                items.push(ListItem::new(Line::from(Span::styled(
                    format!("  ── {last_section} ──"),
                    Style::default()
                        .fg(Color::Rgb(198, 152, 74))
                        .add_modifier(Modifier::BOLD),
                ))));
            }
            let is_selected = index == selected;
            if is_selected {
                // Индекс в `items` больше `selected` на число заголовков секций выше:
                // иначе `ratatui` не докручивает до нижних полей на малом терминале.
                selected_row = items.len();
            }
            let value_text = if *field == Field::LlmStatus {
                self.llm_status()
            } else if *field == Field::LlmAdvanced {
                let shown = self.advanced
                    || connection(&self.config)
                        .map(|connection| connection.provider == "custom")
                        .unwrap_or(false);
                if shown {
                    "показаны"
                } else {
                    "скрыты"
                }
                .to_string()
            } else {
                match (&self.editing, is_selected) {
                    (Some(buffer), true) if field.kind() == Kind::Secret => {
                        format!("{}▏", "•".repeat(buffer.chars().count()))
                    }
                    (Some(buffer), true) => format!("{buffer}▏"),
                    _ => field.value(&self.config),
                }
            };
            let marker = if is_selected { "▶ " } else { "  " };
            let value_color = if *field == Field::LlmStatus {
                Color::Rgb(150, 128, 96)
            } else if is_selected {
                Color::Rgb(255, 214, 132)
            } else {
                Color::Rgb(226, 212, 184)
            };
            items.push(ListItem::new(Line::from(vec![
                Span::raw(marker),
                Span::styled(
                    format!("{:<34}", field.label()),
                    Style::default().fg(Color::Rgb(168, 156, 136)),
                ),
                Span::styled(value_text, Style::default().fg(value_color)),
            ])));
        }

        let mut state = ListState::default();
        if !items.is_empty() {
            state.select(Some(selected_row));
        }
        frame.render_stateful_widget(
            List::new(items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Rgb(120, 84, 40)))
                    .title(format!(" {title} ")),
            ),
            area,
            &mut state,
        );
    }

    /// Вкладка «Настройки».
    fn draw_settings(&self, frame: &mut Frame, area: Rect) {
        self.draw_fields(frame, area, FIELDS, self.selected, "Настройки");
    }

    /// Вкладка «Нейросеть».
    fn draw_llm(&self, frame: &mut Frame, area: Rect) {
        let fields = self.llm_fields();
        self.draw_fields(frame, area, &fields, self.llm_selected, "Нейросеть");
    }

    /// Вкладка «Хоткеи»: комбинации и их занятость.
    fn draw_hotkeys(&self, frame: &mut Frame, area: Rect) {
        let compact = area.width < 60;
        let mut rows = Vec::new();
        let mut combo_width = 12;
        for (index, action) in hotkeys::ACTIONS.iter().enumerate() {
            let combo = self.combos.get(action.id).cloned().unwrap_or_default();
            let (status, color) = self.combo_status(action, &combo);
            let short_status = if combo.is_empty() {
                "не задано"
            } else if status.starts_with("занята") {
                "занято"
            } else if status.starts_with('!') {
                "нельзя"
            } else {
                "свободно"
            };
            let display = hotkeys::display_combo(&combo);
            combo_width = combo_width.max(display.chars().count() as u16).min(24);
            let is_selected = index == self.hotkey;
            let combo_style = Style::default().fg(if is_selected {
                Color::Rgb(255, 214, 132)
            } else {
                Color::Rgb(226, 212, 184)
            });
            let label = Line::styled(action.label, Style::default().fg(Color::Rgb(168, 156, 136)));
            let status = Cell::from(short_status).style(Style::default().fg(color));
            if compact {
                rows.push(
                    Row::new(vec![
                        Cell::from(vec![label, Line::styled(display, combo_style)]),
                        status,
                    ])
                    .height(2),
                );
            } else {
                rows.push(Row::new(vec![
                    Cell::from(label),
                    Cell::from(display).style(combo_style),
                    status,
                ]));
            }
        }

        let widths = if compact {
            vec![Constraint::Fill(1), Constraint::Length(10)]
        } else {
            vec![
                Constraint::Fill(1),
                Constraint::Length(combo_width),
                Constraint::Length(10),
            ]
        };
        let header = if compact {
            vec!["Действие / клавиши", "Статус"]
        } else {
            vec!["Действие", "Клавиши", "Статус"]
        };
        let mut state = TableState::default();
        state.select(Some(self.hotkey));
        frame.render_stateful_widget(
            Table::new(rows, widths)
                .header(
                    Row::new(header)
                        .style(Style::default().fg(Color::Rgb(150, 128, 96)))
                        .bottom_margin(1),
                )
                .column_spacing(2)
                .row_highlight_style(Style::default().add_modifier(Modifier::BOLD))
                .highlight_symbol("▶ ")
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Rgb(120, 84, 40)))
                        .title(" Хоткеи "),
                ),
            area,
            &mut state,
        );
    }

    pub(crate) fn draw(&self, frame: &mut Frame) {
        let area = frame.area();

        // Фон НЕ заливаем: пусть остаётся фон терминала/темы Omarchy.
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(4),
                Constraint::Min(8),
                Constraint::Length(if self.tab == Tab::Hotkeys && area.width < 70 {
                    8
                } else {
                    6
                }),
            ])
            .split(area);

        // На широком терминале справа показываем «библиотеку». На узком —
        // прячем: она не должна мешать настройкам.
        // Декор только на вкладке настроек: на хоткеях нужнее место под
        // статус комбинации.
        let (list_area, decor_area) = if self.tab == Tab::Settings && rows[1].width >= 100 {
            // Пустая колонка-разделитель: даже если шрифт отрисует блоки
            // шире клетки, декор не «наедет» на настройки.
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Min(58),
                    Constraint::Length(2),
                    Constraint::Length(32),
                ])
                .split(rows[1]);
            (cols[0], Some(cols[2]))
        } else {
            (rows[1], None)
        };
        let flame = if self.ui.tick % 2 == 0 { '▲' } else { '△' };
        let tab = |label: &str, active: bool| {
            if active {
                Span::styled(
                    format!(" {label} "),
                    Style::default()
                        .bg(Color::Rgb(120, 84, 40))
                        .fg(Color::Rgb(255, 236, 190))
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled(
                    format!(" {label} "),
                    Style::default().fg(Color::Rgb(150, 128, 96)),
                )
            }
        };

        let header = Paragraph::new(vec![
            Line::from(vec![
                Span::styled(
                    format!("  {flame}  "),
                    Style::default().fg(Color::Rgb(255, 196, 96)),
                ),
                Span::styled(
                    "puptr",
                    Style::default()
                        .fg(Color::Rgb(232, 208, 152))
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" — перевод", Style::default().fg(Color::Rgb(150, 128, 96))),
            ]),
            Line::from(vec![
                tab("Настройки", self.tab == Tab::Settings),
                Span::raw("  "),
                tab("Нейросеть", self.tab == Tab::Llm),
                Span::raw("  "),
                tab("Хоткеи", self.tab == Tab::Hotkeys),
                Span::styled(
                    "   Tab — вкладки",
                    Style::default().fg(Color::Rgb(120, 104, 80)),
                ),
            ]),
        ])
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Rgb(120, 84, 40))),
        );
        frame.render_widget(header, rows[0]);

        // ── тело активной вкладки ───────────────────────────────
        match self.tab {
            Tab::Settings => self.draw_settings(frame, list_area),
            Tab::Llm => self.draw_llm(frame, list_area),
            Tab::Hotkeys => self.draw_hotkeys(frame, list_area),
        }

        // На вкладке хоткеев декор не рисуем: важнее место под статус
        // комбинации («занята: …»).
        if let Some(decor) = decor_area.filter(|_| self.tab == Tab::Settings) {
            draw_library(frame, decor, self.ui.tick);
        }
        // ── подсказка к полю + состояние ──────────────────────────
        let dirty = if self.dirty {
            " ● не сохранено"
        } else {
            ""
        };
        let footer = Paragraph::new(vec![
            Line::from(Span::styled(
                self.current_help(),
                Style::default().fg(Color::Rgb(190, 172, 140)),
            )),
            Line::from(""),
            Line::from(Span::styled(
                format!(" {}{}", self.status, dirty),
                Style::default().fg(Color::Rgb(140, 126, 104)),
            )),
        ])
        .wrap(Wrap { trim: true })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Rgb(120, 84, 40))),
        );
        frame.render_widget(footer, rows[2]);

        // ── модальный выбор из списка ─────────────────────────────
        if let Some(picker) = self.picker.as_ref() {
            let height = (picker.options.len() as u16 + 2).min(area.height.saturating_sub(4));
            let width = 52.min(area.width.saturating_sub(4));
            let popup = centered(area, width, height);
            frame.render_widget(Clear, popup);

            let list: Vec<ListItem> = picker
                .options
                .iter()
                .map(|(_, label)| ListItem::new(label.clone()))
                .collect();
            let mut pstate = ListState::default();
            pstate.select(Some(picker.index));
            frame.render_stateful_widget(
                List::new(list)
                    .highlight_style(
                        Style::default()
                            .bg(Color::Rgb(120, 84, 40))
                            .fg(Color::Rgb(255, 236, 190))
                            .add_modifier(Modifier::BOLD),
                    )
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_style(Style::default().fg(Color::Rgb(198, 152, 74)))
                            .title(format!(" {} ", picker.field.label())),
                    ),
                popup,
                &mut pstate,
            );
        }

        if let Some(wizard) = self.wizard.as_ref() {
            self.draw_wizard(frame, area, wizard);
        }

        if self.languages_open {
            self.draw_languages(frame, area);
        }
    }

    /// Модальный список языков с прокруткой: помещается и в низком терминале.
    fn draw_languages(&self, frame: &mut Frame, area: Rect) {
        let languages: Vec<(&str, &str)> = puptr_core::lang::languages().collect();
        let height = (languages.len() as u16 + 6)
            .min(area.height.saturating_sub(2))
            .max(7);
        let width = 58.min(area.width.saturating_sub(4));
        let popup = centered(area, width, height);
        frame.render_widget(Clear, popup);

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Rgb(198, 152, 74)))
            .title(" Языки ");
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(1),
                Constraint::Length(2),
            ])
            .split(inner);

        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Встроенные языки",
                Style::default()
                    .fg(Color::Rgb(255, 214, 132))
                    .add_modifier(Modifier::BOLD),
            ))),
            chunks[0],
        );

        let items: Vec<ListItem> = languages
            .iter()
            .map(|(code, name)| {
                let enabled = self.config.general.language_enabled(code);
                let native = *code == self.config.general.native_lang;
                let marker = if enabled { "[x]" } else { "[ ]" };
                let suffix = if native { "  (родной)" } else { "" };
                let style = if enabled {
                    Style::default().fg(Color::Rgb(226, 212, 184))
                } else {
                    Style::default().fg(Color::Rgb(120, 104, 80))
                };
                ListItem::new(Line::from(Span::styled(
                    format!("{marker} {code} — {name}{suffix}"),
                    style,
                )))
            })
            .collect();
        let mut state = ListState::default();
        if !items.is_empty() {
            state.select(Some(self.language_cursor.min(items.len() - 1)));
        }
        frame.render_stateful_widget(
            List::new(items).highlight_style(
                Style::default()
                    .bg(Color::Rgb(120, 84, 40))
                    .fg(Color::Rgb(255, 236, 190))
                    .add_modifier(Modifier::BOLD),
            ),
            chunks[1],
            &mut state,
        );

        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    "Модели встроены в сборку · Space — вкл/выкл · Esc — закрыть",
                    Style::default().fg(Color::Rgb(150, 128, 96)),
                )),
            ]),
            chunks[2],
        );
    }

    /// Модальное окно мастера подключения.
    fn draw_wizard(&self, frame: &mut Frame, area: Rect, wizard: &Wizard) {
        let list_len = match wizard.step {
            WizardStep::Provider => config::PROVIDERS.len(),
            WizardStep::Models => wizard.model_options().len().min(12),
            _ => 0,
        };
        let height = (list_len as u16 + 7)
            .max(9)
            .min(area.height.saturating_sub(2));
        let width = 68.min(area.width.saturating_sub(4));
        let popup = centered(area, width, height);
        frame.render_widget(Clear, popup);

        let title = match wizard.step {
            WizardStep::Provider => " Новое подключение · сервис ",
            WizardStep::Endpoint => " Новое подключение · адрес ",
            WizardStep::Key => " Новое подключение · ключ ",
            WizardStep::WaitingLogin => " Новое подключение · ChatGPT ",
            WizardStep::Models => " Новое подключение · модель ",
            WizardStep::ManualModel => " Новое подключение · модель вручную ",
        };
        let mut lines: Vec<Line> = Vec::new();

        match wizard.step {
            WizardStep::Provider => {
                lines.push(Line::from("Выберите сервис:"));
                lines.push(Line::from(""));
                for (index, preset) in config::PROVIDERS.iter().enumerate() {
                    let selected = index == wizard.provider_index;
                    lines.push(choice_line(selected, preset.label));
                }
            }
            WizardStep::Endpoint => {
                lines.push(Line::from("Адрес OpenAI-совместимого API:"));
                lines.push(Line::from(""));
                lines.push(Line::from(format!("{}▏", wizard.buffer)));
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "Например: http://localhost:11434/v1",
                    Style::default().fg(Color::Rgb(150, 128, 96)),
                )));
            }
            WizardStep::Key => {
                lines.push(Line::from("Ключ API (сохранится в системный сейф):"));
                lines.push(Line::from(""));
                lines.push(Line::from(format!(
                    "{}▏",
                    "•".repeat(wizard.buffer.chars().count())
                )));
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "Ключ не попадает в файл конфигурации.",
                    Style::default().fg(Color::Rgb(150, 128, 96)),
                )));
            }
            WizardStep::WaitingLogin => {
                lines.push(Line::from("Откройте браузер и подтвердите вход в ChatGPT."));
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "Окно puptr останется здесь. После входа модели загрузятся сами.",
                    Style::default().fg(Color::Rgb(150, 128, 96)),
                )));
            }
            WizardStep::Models => {
                match &wizard.models {
                    ModelsState::Loading => {
                        lines.push(Line::from("Запрашиваю список моделей у провайдера…"));
                    }
                    ModelsState::Failed(error) => {
                        lines.push(Line::from(Span::styled(
                            format!("Не удалось получить модели: {error}"),
                            Style::default().fg(STATUS_BUSY),
                        )));
                        lines.push(Line::from(""));
                    }
                    ModelsState::Ready(models) if models.is_empty() => {
                        lines.push(Line::from(
                            "Провайдер не вернул подходящих моделей — введите вручную.",
                        ));
                        lines.push(Line::from(""));
                    }
                    ModelsState::Ready(models) => {
                        lines.push(Line::from(format!(
                            "Найдено {} {}. Выберите модель:",
                            models.len(),
                            models_word(models.len())
                        )));
                        lines.push(Line::from(""));
                    }
                }

                let options = wizard.model_options();
                let start = wizard.model_index.saturating_sub(11);
                for (index, (_, label)) in options.iter().enumerate().skip(start).take(12) {
                    lines.push(choice_line(index == wizard.model_index, label));
                }
            }
            WizardStep::ManualModel => {
                lines.push(Line::from("Имя модели у провайдера:"));
                lines.push(Line::from(""));
                lines.push(Line::from(format!("{}▏", wizard.buffer)));
            }
        }

        if let Some(error) = &wizard.error {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                error.clone(),
                Style::default().fg(STATUS_BUSY),
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            match wizard.step {
                WizardStep::Models => "↑↓ выбор · Enter — подключить · Esc — отмена",
                WizardStep::WaitingLogin => {
                    "Подтвердите вход в браузере · Enter — повторить · Esc — отмена"
                }
                _ => "Enter — далее · Esc — отмена",
            },
            Style::default().fg(Color::Rgb(150, 128, 96)),
        )));

        frame.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Rgb(198, 152, 74)))
                    .title(title),
            ),
            popup,
        );
    }
}

fn choice_line(selected: bool, text: &str) -> Line<'static> {
    let marker = if selected { "▶ " } else { "  " };
    Line::from(vec![
        Span::raw(marker),
        Span::styled(
            text.to_string(),
            if selected {
                Style::default()
                    .fg(Color::Rgb(255, 236, 190))
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Rgb(226, 212, 184))
            },
        ),
    ])
}

/// Декоративная «библиотека»: полки с книгами и свеча с анимированным огоньком.
///
/// Рисуем блоками в цветах палитры терминала — поэтому не спорит с темой
/// Omarchy. Панель сама подстраивается под высоту и ширину.
fn draw_library(frame: &mut Frame, area: Rect, tick: u64) {
    if area.height < 6 || area.width < 8 {
        return;
    }
    let width = area.width.saturating_sub(2) as usize;
    let shelf_height = area.height.saturating_sub(5) as usize;

    let mut lines: Vec<Line> = Vec::new();
    for row in 0..shelf_height {
        let shelf = (row / 3) as u64;
        let in_shelf = row % 3;

        if in_shelf == 2 {
            // Полка.
            lines.push(Line::from(Span::styled(
                "─".repeat(width),
                Style::default().fg(Color::Indexed(94)),
            )));
            continue;
        }

        // Книги разной ширины, цвета и высоты: где короче — там просвет,
        // поэтому панель не выглядит глухой стеной.
        let mut spans: Vec<Span> = Vec::new();
        let mut cursor = 0usize;
        for (start, book_width, color, book_height) in shelf_books(shelf, width) {
            if start > cursor {
                spans.push(Span::raw(" ".repeat(start - cursor)));
            }
            let visible = book_height > in_shelf;
            let text = if visible {
                "█".repeat(book_width)
            } else {
                " ".repeat(book_width)
            };
            spans.push(Span::styled(
                text,
                Style::default().fg(Color::Indexed(color)),
            ));
            cursor = start + book_width;
        }
        if cursor < width {
            spans.push(Span::raw(" ".repeat(width - cursor)));
        }
        lines.push(Line::from(spans));
    }

    // Свеча: огонёк меняется каждый тик — это и есть «анимация».
    let flame = if tick % 2 == 0 { "◉" } else { "○" };
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("{:^width$}", format!("( {flame} )")),
        Style::default().fg(Color::Indexed(214)),
    )));
    lines.push(Line::from(Span::styled(
        format!("{:^width$}", "███"),
        Style::default().fg(Color::Indexed(137)),
    )));

    frame.render_widget(Paragraph::new(lines), area);
}

/// Раскладка книг на одной полке: (начало, ширина, цвет, высота).
///
/// Детерминированная, чтобы полки не «мерцали» при перерисовке.
fn shelf_books(shelf: u64, width: usize) -> Vec<(usize, usize, u8, usize)> {
    let mut books = Vec::new();
    let mut x = 0usize;
    let mut seed = (shelf + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);

    while x < width {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let book_width = 1 + (seed >> 60) as usize % 2;
        let book_height = 1 + (seed >> 58) as usize % 2;
        let color = [130u8, 101, 94, 137, 58][(seed >> 56) as usize % 5];
        books.push((x, book_width.min(width - x), color, book_height));
        x += book_width + 1 + (seed >> 52) as usize % 2;
    }
    books
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}
