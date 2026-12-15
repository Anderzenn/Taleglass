//! Shows Amazon's sign-in page in a small window. When Amazon sends the browser back to its
//! "maplanding" address, that address (which carries the one-time sign-in code) is printed on
//! standard output and the window closes. Taleglass starts this program and reads the address.
//!
//! It's a separate program so that Taleglass itself doesn't need WebKitGTK to run.
//!
//! Usage: taleglass-login <sign-in url> [data folder]
//! The data folder holds the web view's cookies and cache (Taleglass deletes it afterwards).
//! Without one, WebView2 on Windows would use a folder next to this program, which may not be writable.
//! Exit codes: 0 signed in, 1 bad arguments or no web view, 2 window closed by the user.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::io::Write;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::{PageLoadEvent, WebContext, WebViewBuilder};

enum Done {
    Url(String),
}

/// The address Amazon finishes on, with the code in it.
fn is_landing(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else { return false };
    let (host_path, query) = rest.split_once('?').unwrap_or((rest, ""));
    host_path.ends_with("/ap/maplanding") && query.contains("openid.oa2.authorization_code=")
}

// A phone browser, so Amazon shows the same sign-in page as the Audible app.
const USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 \
    (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1";

fn main() {
    // Plain http is only accepted from this computer, for testing.
    let Some(start) =
        std::env::args().nth(1).filter(|u| u.starts_with("https://") || u.starts_with("http://127.0.0.1"))
    else {
        eprintln!("usage: taleglass-login <https sign-in url>");
        std::process::exit(1);
    };

    let data_dir = std::env::args().nth(2).map(std::path::PathBuf::from);
    if let Some(d) = &data_dir {
        let _ = std::fs::create_dir_all(d);
    }
    let mut context = WebContext::new(data_dir);

    let event_loop = EventLoopBuilder::<Done>::with_user_event().build();
    let window = match WindowBuilder::new()
        .with_title("Sign in to Audible")
        .with_inner_size(LogicalSize::new(460.0, 760.0))
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(e) => {
            eprintln!("couldn't open a window: {e}");
            std::process::exit(1);
        }
    };

    let on_nav = event_loop.create_proxy();
    let on_load = event_loop.create_proxy();
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(start)
        .with_user_agent(USER_AGENT)
        .with_navigation_handler(move |url| {
            if is_landing(&url) {
                let _ = on_nav.send_event(Done::Url(url));
                return false;
            }
            true
        })
        // Redirects don't always pass the navigation handler; catch the landing page loading too.
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, PageLoadEvent::Started | PageLoadEvent::Finished) && is_landing(&url) {
                let _ = on_load.send_event(Done::Url(url));
            }
        });

    #[cfg(target_os = "linux")]
    let built = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        match window.default_vbox() {
            Some(vbox) => builder.build_gtk(vbox),
            None => {
                eprintln!("couldn't set up the window");
                std::process::exit(1);
            }
        }
    };
    #[cfg(not(target_os = "linux"))]
    let built = builder.build(&window);

    let _webview = match built {
        Ok(w) => w,
        Err(e) => {
            eprintln!("couldn't start the web view: {e}");
            std::process::exit(1);
        }
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Done::Url(url)) => {
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "{url}");
                let _ = out.flush();
                std::process::exit(0);
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => std::process::exit(2),
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn spots_the_landing_address() {
        assert!(super::is_landing(
            "https://www.amazon.com/ap/maplanding?openid.oa2.authorization_code=ANabc&openid.mode=id_res"
        ));
        assert!(!super::is_landing(
            "https://www.amazon.com/ap/signin?openid.return_to=https://www.amazon.com/ap/maplanding"
        ));
    }
}
