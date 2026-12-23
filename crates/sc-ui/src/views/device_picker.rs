//! Keep iced's native picker for all interaction. Its popup disappears on
//! selection, so draw a passive menu in the same position for the exit tail.

use crate::app::Message;
use crate::motion::OverlayMotion;
use crate::theme::{self, AppPalette};
use iced::advanced::widget::{Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Overlay, Shell, layout, overlay, renderer};
use iced::overlay::menu;
use iced::widget::pick_list;
use iced::{Element, Event, Length, Padding, Rectangle, Renderer, Size, Theme, Vector, mouse};

const PADDING: Padding = Padding {
    top: 7.0,
    right: 30.0,
    bottom: 7.0,
    left: 12.0,
};
const TEXT_SIZE: f32 = 11.5;

pub(super) fn view<'a>(
    options: Vec<String>,
    selected: String,
    fade: OverlayMotion,
    pal: AppPalette,
) -> Element<'a, Message> {
    let menu_pal = pal.faded(fade.opacity.value());
    let trigger = pick_list(options.clone(), Some(selected), |choice| {
        Message::DraftAudioDeviceChanged((choice != "System default").then_some(choice))
    })
    .width(Length::Fixed(272.0))
    .padding(PADDING)
    .text_size(TEXT_SIZE)
    .handle(pick_list::Handle::None)
    .style(theme::pick_list_style(pal))
    .on_open(Message::DeviceMenu(true))
    .on_close(Message::DeviceMenu(false))
    .menu_style(theme::pick_menu_style(menu_pal));

    Element::new(Picker {
        trigger: trigger.into(),
        options,
        fade,
        style: Box::new(theme::pick_menu_style(menu_pal)),
    })
}

struct Picker<'a> {
    trigger: Element<'a, Message>,
    options: Vec<String>,
    fade: OverlayMotion,
    style: menu::StyleFn<'static, Theme>,
}

#[derive(Default)]
struct ExitState {
    was_open: bool,
    menu: menu::State,
    hovered: Option<usize>,
}

impl Widget<Message, Theme, Renderer> for Picker<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ExitState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(ExitState::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.trigger)]
    }
    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<ExitState>();
        let open = self.fade.opacity.target() > 0.0;
        // Escape and modal replacement can close the picker externally.
        let was_open = std::mem::replace(&mut state.was_open, open);
        if was_open && !open {
            tree.children[0] = Tree::new(&self.trigger);
        } else {
            tree.diff_children(std::slice::from_ref(&self.trigger));
        }
    }
    fn size(&self) -> Size<Length> {
        self.trigger.as_widget().size()
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.trigger
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.trigger.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.trigger.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.trigger
            .as_widget()
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let offset = self.fade.offset.value();
        if self.fade.opacity.target() > 0.0 {
            return self.trigger.as_widget_mut().overlay(
                &mut tree.children[0],
                layout,
                renderer,
                viewport,
                translation + Vector::new(0.0, offset),
            );
        }
        if self.fade.opacity.closed() {
            return None;
        }
        let state = tree.state.downcast_mut::<ExitState>();
        let popup = menu::Menu::new(
            &mut state.menu,
            &self.options,
            &mut state.hovered,
            |_| Message::Noop,
            None,
            &self.style,
        )
        .width(layout.bounds().width)
        .padding(PADDING)
        .text_size(TEXT_SIZE)
        .overlay(
            layout.position() + translation + Vector::new(0.0, offset),
            *viewport,
            layout.bounds().height,
            Length::Shrink,
        );
        Some(overlay::Element::new(Box::new(ExitMenu(popup))))
    }
}

struct ExitMenu<'a>(overlay::Element<'a, Message, Theme, Renderer>);

impl Overlay<Message, Theme, Renderer> for ExitMenu<'_> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        // Only the child has geometry. The overlay itself has no hit region.
        layout::Node::with_children(Size::ZERO, vec![self.0.as_overlay_mut().layout(renderer, bounds)])
    }
    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
    ) {
        if let Some(child) = layout.children().next() {
            self.0
                .as_overlay()
                .draw(renderer, theme, style, child, mouse::Cursor::Unavailable);
        }
    }
}
