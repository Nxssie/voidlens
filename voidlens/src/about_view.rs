//! ACERCA DE: what Void Lens is, whose work it carries on, its licence, and what it is not.

use crate::{
    desktop::*,
    pages::{self, note, prose, section},
    updater,
};
use gpui::{prelude::*, *};

const LINKS: [(&str, &str, &str); 4] = [
    (
        "repo",
        "CÓDIGO DE VOID LENS",
        "https://github.com/Nxssie/voidlens",
    ),
    (
        "upstream",
        "TENNOSCOPE ORIGINAL",
        "https://github.com/Deftera186/tennoscope",
    ),
    (
        "license",
        "LICENCIA GPL-3.0",
        "https://www.gnu.org/licenses/gpl-3.0.html",
    ),
    (
        "issues",
        "INCIDENCIAS",
        "https://github.com/Nxssie/voidlens/issues",
    ),
];

pub struct AboutView;

fn clause(index: &'static str, title: &'static str, body: &'static str) -> Div {
    div()
        .flex()
        .gap(px(18.))
        .px(px(16.))
        .py(px(14.))
        .bg(rgb(palette().plate))
        .child(
            div()
                .flex_none()
                .w(px(28.))
                .child(mark(index, 18., palette().platinum_deep)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .flex_1()
                .min_w_0()
                .child(register(title, 9., palette().platinum))
                .child(prose(body)),
        )
}

impl Render for AboutView {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let links = LINKS.map(|(id, label, url)| {
            stamp(id, format!("{label} ↗")).on_click(move |_, _, cx| cx.open_url(url))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(pages::head(
                f32::from(window.viewport_size().width),
                "ACERCA DE",
                format!(
                    "Void Lens {} · registro local de tasación para Warframe. Libre, de código abierto y sin cuenta en la nube.",
                    updater::CURRENT
                ),
            ))
            .child(
                section("I", "ORIGEN Y LICENCIA")
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .p(px(1.))
                            .bg(rgb(palette().rule))
                            .child(clause(
                                "I",
                                "DERIVA DE TENNOSCOPE",
                                "Void Lens es una obra derivada de TennoScope, de Deftera186. Reutiliza su núcleo, su lector de recompensas y su diseño de registro de tasación, llevados a una ventana nativa.",
                            ))
                            .child(clause(
                                "II",
                                "GPL-3.0-ONLY",
                                "Se distribuye bajo la Licencia Pública General de GNU, versión 3 exclusivamente. Puedes usarlo, estudiarlo, modificarlo y redistribuirlo; las obras derivadas deben mantener la misma licencia y ofrecer su código.",
                            ))
                            .child(clause(
                                "III",
                                "LOCAL PRIMERO",
                                "La colección, los ajustes y los informes se guardan en esta máquina. Void Lens no tiene telemetría. Solo habla con warframe.market, WFCD, GitHub (para buscar versiones) y, con el acceso Completo, mobile.warframe.com.",
                            )),
                    ),
            )
            .child(
                section("II", "SIN AFILIACIÓN").child(
                    div().px(px(16.)).py(px(14.)).bg(rgb(palette().plate)).border_l_2().border_color(rgb(palette().gold)).child(prose(
                        "Void Lens no está afiliado, patrocinado ni respaldado por Digital Extremes Ltd. Warframe y sus logotipos son marcas de Digital Extremes Ltd. Los iconos del juego se muestran solo para identificar objetos. Usar herramientas de terceros con el juego puede tener riesgos para la cuenta; el acceso Completo lee la memoria del proceso en solo lectura.",
                    )),
                ),
            )
            .child(
                section("III", "ENLACES")
                    .child(div().flex().flex_wrap().gap(px(10.)).children(links))
                    .child(note(
                        format!(
                            "Las versiones de Void Lens se publican como {}* en {}.",
                            updater::TAG_PREFIX,
                            updater::RELEASES_PAGE
                        ),
                        palette().platinum_deep,
                    )),
            )
    }
}
