//! The icons of Hubbub, and its name.

use leptos::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Admin,
    Archive,
    Ask,
    Attach,
    Back,
    Bell,
    Book,
    Bookmark,
    Bot,
    Case,
    Channel,
    Chat,
    Check,
    Clock,
    Close,
    Code,
    Compose,
    Copy,
    Device,
    Down,
    Download,
    Edit,
    Exit,
    Eye,
    File,
    Flip,
    Forward,
    Globe,
    Grow,
    HangUp,
    Hash,
    Info,
    Key,
    Link,
    Lock,
    Mic,
    MicOff,
    More,
    Muted,
    Pause,
    Phone,
    Pin,
    Play,
    Plugin,
    Plus,
    Reply,
    Right,
    Screen,
    Search,
    Send,
    Shrink,
    Sliders,
    Smile,
    Space,
    Stop,
    Sun,
    Thread,
    Translate,
    Trash,
    Up,
    User,
    Users,
    Video,
    VideoOff,
    Warn,
    Widget,
}

impl Icon {
    const fn path(self) -> &'static str {
        match self {
            Self::Admin => "M10 3.5l5.5 2v4.2c0 3.3-2.3 5.7-5.5 6.8-3.2-1.1-5.5-3.5-5.5-6.8V5.5z",
            Self::Archive => "M3.5 4.5h13v3.2h-13zM4.8 7.7v7.8h10.4V7.7M8.3 10.6h3.4",
            Self::Ask => "M6.2 7C6.4 5 7.9 3.8 10 3.8c2.3 0 3.9 1.3 3.9 3.1 0 2.8-3.9 2.7-3.9 5.6M10 16.2h.01",
            Self::Attach => {
                "M14.8 9.3l-5.2 5.2a3.2 3.2 0 0 1-4.5-4.5l6-6a2.1 2.1 0 0 1 3 3l-5.9 5.9a1 1 0 0 1-1.5-1.5l5.2-5.2"
            }
            Self::Back => "M11.8 5l-5 5 5 5",
            Self::Bell => "M5.5 13.5V9a4.5 4.5 0 0 1 9 0v4.5M4 13.5h12M8.5 16h3",
            Self::Book => {
                "M10 5.7C8.6 4.7 6.6 4.2 3.8 4.3v10.4c2.8-.1 4.8.4 6.2 1.4 1.4-1 3.4-1.5 6.2-1.4V4.3c-2.8-.1-4.8.4-6.2 1.4zM10 5.7v10.4"
            }
            Self::Bookmark => "M6 4h8v12l-4-3-4 3z",
            Self::Bot => {
                "M6.3 7.8h7.4a1.8 1.8 0 0 1 1.8 1.8v4.1a1.8 1.8 0 0 1-1.8 1.8H6.3a1.8 1.8 0 0 1-1.8-1.8V9.6a1.8 1.8 0 0 1 1.8-1.8zM10 7.8V4.6M10 4.4h.01M8 11.6h.01M12 11.6h.01M2.8 10.8v1.8M17.2 10.8v1.8"
            }
            Self::Case => "M4 7.3h12v8.2H4zM7.6 7.3V5h4.8v2.3M4 11.2h12",
            Self::Channel => "M4 8.5v3h2.5l7 3.5V5l-7 3.5zM15.8 8.3a2.4 2.4 0 0 1 0 3.4M6.8 11.7l1 3.8",
            Self::Chat => {
                "M10 4c4 0 6.8 2.4 6.8 5.7s-2.8 5.7-6.8 5.7c-.9 0-1.7-.1-2.4-.3L4 16.4l.9-2.9c-1.1-1-1.7-2.3-1.7-3.8C3.2 6.4 6 4 10 4z"
            }
            Self::Check => "M4.5 10.5L8 14l7.5-8",
            Self::Clock => "M16.5 10a6.5 6.5 0 1 1-13 0 6.5 6.5 0 0 1 13 0zM10 6.5V10l2.5 1.7",
            Self::Close => "M5.5 5.5l9 9M14.5 5.5l-9 9",
            Self::Code => "M7 6l-4 4 4 4M13 6l4 4-4 4",
            Self::Compose => {
                "M11 4.5H6A1.5 1.5 0 0 0 4.5 6v8A1.5 1.5 0 0 0 6 15.5h8a1.5 1.5 0 0 0 1.5-1.5V9M9 11l.4-2.2 5.3-5.3a1.1 1.1 0 0 1 1.6 0l.2.2a1.1 1.1 0 0 1 0 1.6l-5.3 5.3z"
            }
            Self::Copy => "M8 8h7.5v7.5H8zM12 8V4.5H4.5V12H8",
            Self::Device => "M4 5h12v8H4zM7.5 16h5M10 13v3",
            Self::Down => "M5 7.5l5 5 5-5",
            Self::Download => "M10 4v8M6.5 8.8L10 12.3l3.5-3.5M4.5 15.8h11",
            Self::Edit => "M4.5 15.5l.7-3.2 7.9-7.9a1.3 1.3 0 0 1 1.8 0l.7.7a1.3 1.3 0 0 1 0 1.8l-7.9 7.9z",
            Self::Exit => "M11.5 4.5H5v11h6.5M9 10h7.5M13.5 7l3 3-3 3",
            Self::Eye => {
                "M2.5 10C4.3 6.7 6.9 5 10 5s5.7 1.7 7.5 5c-1.8 3.3-4.4 5-7.5 5s-5.7-1.7-7.5-5zM12.3 10a2.3 2.3 0 1 1-4.6 0 2.3 2.3 0 0 1 4.6 0z"
            }
            Self::File => "M6 3.5h5.5L15 7v9.5H6zM11.3 3.5v3.7H15",
            Self::Forward => "M12 5l4 4-4 4M15.7 9H9a5 5 0 0 0-5 5v1",
            Self::Globe => {
                "M16.5 10a6.5 6.5 0 1 1-13 0 6.5 6.5 0 0 1 13 0zM3.5 10h13M10 3.5c1.9 1.9 2.7 4.1 2.7 6.5s-.8 4.6-2.7 6.5c-1.9-1.9-2.7-4.1-2.7-6.5s.8-4.6 2.7-6.5z"
            }
            Self::Info => "M16.5 10a6.5 6.5 0 1 1-13 0 6.5 6.5 0 0 1 13 0zM10 9.3v4M10 6.7h.01",
            Self::Key => "M11 9a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0zM10.6 10.7l5.4 4.8M14 13.5l1.3-1.5",
            Self::Link => {
                "M8.5 11.5a2.8 2.8 0 0 0 4 0l2.7-2.7a2.8 2.8 0 0 0-4-4l-1 1M11.5 8.5a2.8 2.8 0 0 0-4 0l-2.7 2.7a2.8 2.8 0 0 0 4 4l1-1"
            }
            Self::Lock => "M5.5 9h9v6.5h-9zM7.2 9V7a2.8 2.8 0 0 1 5.6 0v2",
            Self::Mic => {
                "M12.4 6v3.8a2.4 2.4 0 0 1-4.8 0V6a2.4 2.4 0 0 1 4.8 0zM5.2 9.6a4.8 4.8 0 0 0 9.6 0M10 14.4v2.4"
            }
            Self::MicOff => {
                "M12.4 9.8V6a2.4 2.4 0 0 0-4.7-.7M7.6 8v1.8a2.4 2.4 0 0 0 3.4 2.2M5.2 9.6a4.8 4.8 0 0 0 7.7 3.8M14.8 9.6c0 .5-.1 1-.2 1.4M10 14.4v2.4M4 4l12 12"
            }
            Self::More => "M5 10h.01M10 10h.01M15 10h.01",
            Self::Flip => {
                "M4.5 8.6a5.7 5.7 0 0 1 10-2.4M15.5 11.4a5.7 5.7 0 0 1-10 2.4M14.7 3.4v2.9h-2.9M5.3 16.6v-2.9h2.9"
            }
            Self::Grow => "M11.8 8.2L16 4M12.4 4H16v3.6M8.2 11.8L4 16M7.6 16H4v-3.6",
            Self::Hash => "M8.4 4.2L7 15.8M13 4.2l-1.4 11.6M4.6 7.8h11.8M3.6 12.2h11.8",
            Self::HangUp => "M3 12.1c3.9-3.9 10.1-3.9 14 0l-1.6 2.4-3.1-1v-2a8.4 8.4 0 0 0-4.6 0v2l-3.1 1z",
            Self::Phone => {
                "M6.1 3.6h2.1l1.2 3.1-1.6 1.2a8.9 8.9 0 0 0 4.3 4.3l1.2-1.6 3.1 1.2v2.1a1.5 1.5 0 0 1-1.6 1.5A11.4 11.4 0 0 1 4.6 5.2a1.5 1.5 0 0 1 1.5-1.6z"
            }
            Self::Screen => "M3.5 4.5h13v8.8h-13zM7.4 16.2h5.2M10 10.8V7.2M8.3 8.8L10 7.1l1.7 1.7",
            Self::Shrink => "M16 4l-4.3 4.3M11.7 4.7v3.6h3.6M4 16l4.3-4.3M8.3 15.3v-3.6H4.7",
            Self::Video => "M3.5 6h8.7v8H3.5zM12.2 9.2l4.3-2.6v6.8l-4.3-2.6",
            Self::VideoOff => "M7.4 6h4.8v4.9M12.2 9.2l4.3-2.6v6.8l-2.6-1.6M12.2 14H3.5V6h.8M4 4l12 12",
            Self::Muted => "M6.6 6.2A4.5 4.5 0 0 1 14.5 9v2.4M5.5 9.2v4.3h8M4 13.5h1.5M8.5 16h3M3.8 3.8l12.4 12.4",
            Self::Pause => "M7.4 5.2v9.6M12.6 5.2v9.6",
            Self::Pin => "M7.5 4h5M8.3 4l-.5 4.6-2 2.1v1h8.4v-1l-2-2.1L11.7 4M10 11.7V16",
            Self::Play => "M7 4.8L15 10l-8 5.2z",
            Self::Plugin => "M4 4.5h5v5H4zM4 11.5h5v5H4zM11 11.5h5v5h-5zM13.5 4.3v5M11 6.8h5",
            Self::Plus => "M10 4.5v11M4.5 10h11",
            Self::Reply => "M8 5L4 9l4 4M4.3 9H11a5 5 0 0 1 5 5v1",
            Self::Right => "M8 5l5 5-5 5",
            Self::Search => "M14 9A5 5 0 1 1 4 9a5 5 0 0 1 10 0zM12.7 12.7l3.8 3.8",
            Self::Send => "M3.5 9.4l12.8-5.7-4.7 12.8L9 11zM9 11l3.2-3.2",
            Self::Sliders => {
                "M4 6.5h6.5M14.5 6.5H16M4 13.5h1.5M9.5 13.5H16M14.5 6.5a2 2 0 1 1-4 0 2 2 0 0 1 4 0zM9.5 13.5a2 2 0 1 1-4 0 2 2 0 0 1 4 0z"
            }
            Self::Smile => {
                "M16.5 10a6.5 6.5 0 1 1-13 0 6.5 6.5 0 0 1 13 0zM7.2 11.6c.6 1 1.6 1.5 2.8 1.5s2.2-.5 2.8-1.5M7.8 8.1h.01M12.2 8.1h.01"
            }
            Self::Space => "M10 3.8l6.6 3.3L10 10.4 3.4 7.1zM3.4 10.3l6.6 3.3 6.6-3.3M3.4 13.4l6.6 3.3 6.6-3.3",
            Self::Stop => "M6 6h8v8H6z",
            Self::Sun => {
                "M13 10a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM10 3.5v1.2M10 15.3v1.2M3.5 10h1.2M15.3 10h1.2M5.4 5.4l.9.9M13.7 13.7l.9.9M14.6 5.4l-.9.9M6.3 13.7l-.9.9"
            }
            Self::Thread => "M5 3.8v9.4a2 2 0 0 0 2 2h1.6M5 8.2h3.6M11.4 8.2H16M11.4 15.2H16",
            Self::Translate => {
                "M3.5 5.5h7M7 4v1.5M9 5.5c-.5 3-2.4 5-5 6M5 7.8c.8 1.7 2.2 2.9 4 3.5M10 16l3-7.5 3 7.5M11 13.7h4"
            }
            Self::Trash => "M4.5 6h11M8 6V4.5h4V6M6 6l.6 9.5h6.8L14 6M8.8 8.8v4M11.2 8.8v4",
            Self::Up => "M5 12.5l5-5 5 5",
            Self::User => "M13 7a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM4.5 16c.6-2.9 2.7-4.5 5.5-4.5s4.9 1.6 5.5 4.5",
            Self::Users => {
                "M9.8 7.2a2.6 2.6 0 1 1-5.2 0 2.6 2.6 0 0 1 5.2 0zM2.5 15.5c.5-2.6 2.2-4 4.7-4s4.2 1.4 4.7 4M12.3 4.9a2.6 2.6 0 0 1 0 4.7M13.6 11.7c2 .4 3.4 1.7 3.9 3.8"
            }
            Self::Warn => "M10 4L3.5 15.5h13zM10 8.5v3.3M10 13.7h.01",
            Self::Widget => {
                "M3.8 4.5h12.4v11H3.8zM6.8 8h3.4M6.8 12h1.6M12.4 7l1.9 1.9M14.3 7l-1.9 1.9M10.8 12h2.6"
            }
        }
    }

    /// A heavier line for the few icons that are little more than a stroke or dots.
    const fn is_bold(self) -> bool {
        matches!(self, Self::Ask | Self::More)
    }
}

#[component]
pub fn Glyph(icon: Icon) -> impl IntoView {
    view! {
        <svg class="icon" class:bold=icon.is_bold() viewBox="0 0 20 20" aria-hidden="true">
            <path d=icon.path()/>
        </svg>
    }
}

/// Google's mark. They ask everyone to use it in exactly these colors.
#[component]
pub fn GoogleMark() -> impl IntoView {
    view! {
        <svg class="google-mark" viewBox="0 0 48 48" aria-hidden="true">
            <path fill="var(--google-red)" d="M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z"/>
            <path fill="var(--google-blue)" d="M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z"/>
            <path fill="var(--google-yellow)" d="M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z"/>
            <path fill="var(--google-green)" d="M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z"/>
        </svg>
    }
}

/// One tick: sent. Two ticks: someone has seen it.
#[component]
pub fn Receipt(#[prop(into)] read: Signal<bool>) -> impl IntoView {
    // The second one only moves in when somebody sees it right now, not for everything that was seen long ago.
    let long_ago = read.get_untracked();
    view! {
        <svg class="receipt" class:read=read viewBox="0 0 18 12" role="img"
            aria-label=move || if read.get() { t!("Seen") } else { t!("Sent") }>
            <path d="M1.8 6.7 5 9.8 11 3"/>
            <Show when=move || read.get()><path class="second" class:fresh=!long_ago d="M9.4 9.2 10 9.8 16 3"/></Show>
        </svg>
    }
}

/// Bars that move like voices, for when something is on its way.
#[component]
pub fn Buzz() -> impl IntoView {
    view! { <span class="buzz" aria-hidden="true"><i></i><i></i><i></i><i></i></span> }
}

/// The name, built from one stem and one bowl. With `opening` the letters turn up one after another, like people who
/// join a conversation.
#[component]
pub fn Wordmark(#[prop(optional)] opening: bool) -> impl IntoView {
    const H: &str = "M0 10a6 6 0 0 1 6-6h10a6 6 0 0 1 6 6V34.13A34.5 34.5 0 0 1 77.5 61.5V90a6 6 0 0 1-6 6h-10a6 6 0 0 1-6-6V61.5a16.75 16.75 0 0 0-33.5 0V90a6 6 0 0 1-6 6h-10a6 6 0 0 1-6-6z";
    const U: &str = "M0 33a6 6 0 0 1 6-6h10a6 6 0 0 1 6 6V61.5a16.75 16.75 0 0 0 33.5 0V33a6 6 0 0 1 6-6h10a6 6 0 0 1 6 6V90a6 6 0 0 1-6 6h-10a6 6 0 0 1-6-6V88.87A34.5 34.5 0 0 1 0 61.5z";
    const B: &str = "M0 10a6 6 0 0 1 6-6h10a6 6 0 0 1 6 6V34.13A34.5 34.5 0 1 1 22 88.87V90a6 6 0 0 1-6 6h-10a6 6 0 0 1-6-6zM25.5 61.5a15.5 15.5 0 1 0 31 0a15.5 15.5 0 1 0-31 0z";
    view! {
        <svg class="wordmark" class:opening=opening viewBox="0 0 502.5 100" role="img" aria-label="Hubbub">
            {[H, U, B, B, U, B]
                .into_iter()
                .enumerate()
                .map(|(i, letter)| {
                    view! {
                        <g transform=format!("translate({} 0)", i * 85)>
                            <path fill-rule="evenodd" d=letter style=format!("--i: {i}")/>
                        </g>
                    }
                })
                .collect_view()}
        </svg>
    }
}
