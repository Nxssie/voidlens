//! ACERCA DE: what Void Lens is, whose work it carries on, its licence, and what it is not.

use crate::{
    desktop::*,
    pages::{self, note, prose, section},
    updater,
};
use gpui::{prelude::*, *};

/// The outer links, in the active language.
fn links() -> [(&'static str, &'static str, &'static str); 4] {
    [
        (
            "repo",
            tr!("CÓDIGO DE VOID LENS", "VOID LENS SOURCE CODE"),
            "https://github.com/Nxssie/voidlens",
        ),
        (
            "upstream",
            tr!("TENNOSCOPE ORIGINAL", "ORIGINAL TENNOSCOPE"),
            "https://github.com/Deftera186/tennoscope",
        ),
        (
            "license",
            tr!("LICENCIA GPL-3.0", "GPL-3.0 LICENSE"),
            "https://www.gnu.org/licenses/gpl-3.0.html",
        ),
        (
            "issues",
            tr!("INCIDENCIAS", "ISSUES"),
            "https://github.com/Nxssie/voidlens/issues",
        ),
    ]
}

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
        let links = links().map(|(id, label, url)| {
            stamp(id, format!("{label} ↗")).on_click(move |_, _, cx| cx.open_url(url))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(pages::head(
                f32::from(window.viewport_size().width),
                tr!("ACERCA DE", "ABOUT"),
                trf!(
                    "Void Lens {} · registro local de tasación para Warframe. Libre, de código abierto y sin cuenta en la nube.",
                    "Void Lens {} · local pricing ledger for Warframe. Free, open source and with no cloud account.",
                    updater::CURRENT
                ),
            ))
            .child(
                section("I", tr!("ORIGEN Y LICENCIA", "ORIGIN AND LICENSE"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .p(px(1.))
                            .bg(rgb(palette().rule))
                            .child(clause(
                                "I",
                                tr!("DERIVA DE TENNOSCOPE", "DERIVED FROM TENNOSCOPE"),
                                tr!(
                                    "Void Lens es una obra derivada de TennoScope, de Deftera186. Reutiliza su núcleo, su lector de recompensas y su diseño de registro de tasación, llevados a una ventana nativa.",
                                    "Void Lens is a derivative work of TennoScope, by Deftera186. It reuses its core, its reward reader and its pricing ledger design, brought to a native window."
                                ),
                            ))
                            .child(clause(
                                "II",
                                "GPL-3.0-ONLY",
                                tr!(
                                    "Se distribuye bajo la Licencia Pública General de GNU, versión 3 exclusivamente. Puedes usarlo, estudiarlo, modificarlo y redistribuirlo; las obras derivadas deben mantener la misma licencia y ofrecer su código.",
                                    "Distributed under the GNU General Public License, version 3 only. You may use, study, modify and redistribute it; derivative works must keep the same license and offer their source code."
                                ),
                            ))
                            .child(clause(
                                "III",
                                tr!("LOCAL PRIMERO", "LOCAL FIRST"),
                                tr!(
                                    "La colección, los ajustes y los informes se guardan en esta máquina. Void Lens no tiene telemetría. Solo habla con warframe.market, WFCD, GitHub (para buscar versiones) y, con el acceso Completo, mobile.warframe.com.",
                                    "The collection, settings and reports are kept on this machine. Void Lens has no telemetry. It only talks to warframe.market, WFCD, GitHub (to check for releases) and, with Full access, mobile.warframe.com."
                                ),
                            )),
                    ),
            )
            .child(
                section("II", tr!("SIN AFILIACIÓN", "NO AFFILIATION")).child(
                    div().px(px(16.)).py(px(14.)).bg(rgb(palette().plate)).border_l_2().border_color(rgb(palette().gold)).child(prose(
                        tr!(
                            "Void Lens no está afiliado, patrocinado ni respaldado por Digital Extremes Ltd. Warframe y sus logotipos son marcas de Digital Extremes Ltd. Los iconos del juego se muestran solo para identificar objetos. Usar herramientas de terceros con el juego puede tener riesgos para la cuenta; el acceso Completo lee la memoria del proceso en solo lectura.",
                            "Void Lens is not affiliated with, sponsored or endorsed by Digital Extremes Ltd. Warframe and its logos are trademarks of Digital Extremes Ltd. Game icons are shown only to identify items. Using third-party tools with the game may carry account risks; Full access reads the process memory read-only."
                        ),
                    )),
                ),
            )
            .child(
                section("III", tr!("ENLACES", "LINKS"))
                    .child(div().flex().flex_wrap().gap(px(10.)).children(links))
                    .child(note(
                        trf!(
                            "Las versiones de Void Lens se publican como {}* en {}.",
                            "Void Lens releases are published as {}* on {}.",
                            updater::TAG_PREFIX,
                            updater::RELEASES_PAGE
                        ),
                        palette().platinum_deep,
                    )),
            )
    }
}
