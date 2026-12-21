//! Рендер облачка в PNG — чтобы смотреть внешний вид без запуска на экране.
//!
//! ```bash
//! cargo run -p puptr-popup --example render_png -- /tmp/p.png "текст" anime
//! cargo run -p puptr-popup --example render_png -- /tmp/p.png "Guten Tag" anime source de
//! cargo run -p puptr-popup --example render_png -- /tmp/p.png "Заголовок" anime pick
//! cargo run -p puptr-popup --example render_png -- /tmp/p.png "текст" anime menu
//! ```

use puptr_popup::render::{Renderer, View, render};
use puptr_popup::theme::Theme;

fn languages() -> Vec<(String, String)> {
    puptr_core::lang::languages()
        .map(|(code, name)| (code.to_string(), name.to_string()))
        .collect()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .unwrap_or_else(|| "/tmp/opencode/popup_render.png".to_string());
    let text = args.next().unwrap_or_else(|| {
        "Привет! Так выглядит облачко перевода: текст переносится по строкам, \
         а панель подстраивается под содержимое."
            .to_string()
    });
    let theme = Theme::load(&args.next().unwrap_or_else(|| "anime".to_string()));
    let mode = args.next().unwrap_or_default();
    let source_arg = args.next();

    let mut view = View::new(text);
    match mode.as_str() {
        // Замер скорости отрисовки: сколько стоит один кадр прокрутки.
        "bench" => {
            let mut renderer = Renderer::new();
            let mut bench_view = View::new("Привет").with_chip("ru").with_menu(languages());
            bench_view.visible = 10;

            let runs = 60;
            let start = std::time::Instant::now();
            for step in 0..runs {
                bench_view.scroll = step % 10;
                renderer.render(&bench_view, &theme);
            }
            let total = start.elapsed();

            // Сколько стоило создание отрисовщика — именно это мы убрали
            // из каждого кадра.
            let fresh = std::time::Instant::now();
            for _ in 0..5 {
                let _ = Renderer::new();
            }
            let fresh_each = fresh.elapsed() / 5;

            println!(
                "{runs} кадров за {total:?} → {:.2} мс на кадр",
                total.as_secs_f64() * 1000.0 / runs as f64
            );
            println!(
                "создание отрисовщика (было в каждом кадре): {:.2} мс",
                fresh_each.as_secs_f64() * 1000.0
            );
            return;
        }
        // Открытый список языков при обычном переводе.
        "menu" => {
            view = view.with_chip("ru").with_menu(languages());
            view.hover = Some(2);
            view.visible = 10;
        }
        // Подсказка про горячие клавиши внизу панели.
        "hint" => {
            view = view.with_source("en").with_chip("ru");
            view.hint = Some(puptr_popup::hints::translation_hint(
                &puptr_platform::hotkeys::current(),
                false,
            ));
        }
        // Значок языка-источника слева сверху.
        "source" => {
            view = view
                .with_source(source_arg.unwrap_or_else(|| "de".to_string()))
                .with_chip("ru");
        }
        // Экран выбора языка: окно из 10 пунктов, прокручено к текущему.
        "pick" => {
            view = view.with_menu(languages());
            view.mark = Some(12);
            view.visible = 10;
            view.scroll = 3;
        }
        // Обычный перевод.
        _ => view = view.with_chip("ru"),
    }

    let (pixmap, layout) = render(&view, &theme);
    let png = pixmap.encode_png().expect("не удалось закодировать PNG");
    std::fs::write(&path, png).expect("не удалось записать файл");

    println!("готово: {path} ({}x{})", layout.width, layout.height);
}
