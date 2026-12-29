//! Configurações › Registro de erros (#252): opens the log where the app
//! keeps what went wrong.

use gpui_kit::component::button::Button;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{ClickEvent, SharedString, Window, div};
use mascate_platform::{error_log_file, log_error};

use crate::appearance::look;
use crate::failures;
use crate::kit;

#[derive(Default)]
pub struct ErrorLogSection {
    /// Why the log could not be opened.
    error: Option<SharedString>,
}

impl ErrorLogSection {
    fn open(&mut self, cx: &mut Context<Self>) {
        self.error = match error_log_file() {
            Some(Ok(path)) => {
                cx.open_with_system(&path);
                None
            }
            Some(Err(error)) => {
                log_error!("could not open the error log: {error}");
                Some(failures::technical("Não consegui abrir o registro", &error).into())
            }
            None => Some("Não encontrei a pasta de dados do usuário.".into()),
        };
        cx.notify();
    }
}

impl Render for ErrorLogSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        v_flex()
            .gap_3()
            .items_start()
            .child(div().text_sm().text_color(t.text2).child(
                "Quando algo falha, o Mascate anota aqui o que foi e quando. \
                 O arquivo fica neste computador e não é enviado a ninguém.",
            ))
            .child(
                Button::new("open-error-log")
                    .label("Abrir o registro de erros")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open(cx))),
            )
            .children(self.error.clone().map(|error| kit::error_notice(error, cx)))
    }
}
