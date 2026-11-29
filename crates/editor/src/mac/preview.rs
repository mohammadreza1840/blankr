//! Rendered Markdown in a web view with JavaScript off, shown over the editor. The web
//! view is only created while a preview is visible.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use block2::DynBlock;
use blankr_core::{DocumentKind, markdown};
use blankr_ui::mac::{Backdrop, mtm, ns};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSColor, NSView, NSWorkspace};
use objc2_foundation::{
    NSBundle, NSNumber, NSObject, NSObjectNSKeyValueCoding, NSObjectProtocol, NSRect, NSURL,
};
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationType, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore,
};

define_class!(
    // SAFETY: NSObject allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrLinkPolicy"]
    struct Links;

    unsafe impl NSObjectProtocol for Links {}

    unsafe impl WKNavigationDelegate for Links {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            web: &WKWebView,
            action: &WKNavigationAction,
            decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // SAFETY: reading the properties of a navigation action.
            let (kind, url) = unsafe { (action.navigationType(), action.request().URL()) };
            let (WKNavigationType::LinkActivated, Some(url)) = (kind, url) else {
                // The initial load.
                decide.call((WKNavigationActionPolicy::Allow,));
                return;
            };
            let absolute = |u: &NSURL| u.absoluteString().map(|s| s.to_string()).unwrap_or_default();
            let target = absolute(&url);
            // In-page jumps to #anchors.
            // SAFETY: reading the current address.
            if url.fragment().is_some()
                && let Some(current) = unsafe { web.URL() }
                && target.starts_with(absolute(&current).split('#').next().unwrap_or_default())
            {
                decide.call((WKNavigationActionPolicy::Allow,));
                return;
            }
            decide.call((WKNavigationActionPolicy::Cancel,));
            if url.isFileURL()
                && let Some(path) = url.path().map(|p| PathBuf::from(p.to_string()))
                && path.is_file()
                && DocumentKind::opens_in_tab(&path)
            {
                // Another local document opens in a tab. Deferred: this view may be replaced.
                blankr_ui::mac::after(0.0, move || {
                    super::with(|app| app.open_files(&[path]));
                });
                return;
            }
            // Anything else goes to its own app.
            let scheme = url.scheme().map(|s| s.to_string().to_lowercase()).unwrap_or_default();
            if matches!(scheme.as_str(), "http" | "https" | "mailto" | "file") {
                NSWorkspace::sharedWorkspace().openURL(&url);
            }
        }
    }
);

/// WebKit is large, so it is loaded only once a preview is actually wanted. (The build
/// drops it from the libraries loaded at launch.)
fn load_web_kit() {
    let path = ns("/System/Library/Frameworks/WebKit.framework");
    // SAFETY: loading a system framework runs only Apple's initializers.
    let loaded = NSBundle::bundleWithPath(&path).is_some_and(|bundle| unsafe { bundle.load() });
    assert!(loaded, "WebKit is part of macOS");
}

struct Shown {
    web: Retained<WKWebView>,
    _links: Retained<Links>,
    /// Tab, source text and folder of what is loaded.
    loaded: (String, String, Option<PathBuf>),
}

pub struct Preview {
    /// Covers the editor with its background color while a preview shows.
    pub view: Retained<Backdrop>,
    shown: RefCell<Option<Shown>>,
}

impl Preview {
    pub fn new() -> Preview {
        let view = Backdrop::new(Some(NSColor::textBackgroundColor()), &[]);
        view.on_layout(|view| {
            let bounds = view.bounds();
            for child in view.subviews() {
                child.setFrame(bounds);
            }
        });
        view.setHidden(true);
        Preview { view, shown: RefCell::new(None) }
    }

    pub fn hide(&self) {
        self.view.setHidden(true);
        if let Some(shown) = self.shown.borrow_mut().take() {
            shown.web.removeFromSuperview();
        }
    }

    pub fn is_visible(&self) -> bool {
        !self.view.isHidden()
    }

    pub fn show(&self, tab: &str, source: &str, folder: Option<&Path>, zoom: f64) {
        let mut shown = self.shown.borrow_mut();
        let shown = shown.get_or_insert_with(|| {
            load_web_kit();
            let mtm = mtm();
            // SAFETY: configuring a new web view before first use.
            let (web, links) = unsafe {
                let configuration = WKWebViewConfiguration::new(mtm);
                configuration.defaultWebpagePreferences().setAllowsContentJavaScript(false);
                configuration.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
                let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), NSRect::ZERO, &configuration);
                let links: Retained<Links> = msg_send![Links::alloc(mtm), init];
                web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*links)));
                // Let the editor background show through.
                web.setValue_forKey(Some(&NSNumber::new_bool(false)), &ns("drawsBackground"));
                web.setAllowsMagnification(false);
                (web, links)
            };
            self.view.addSubview(&web);
            web.setFrame(self.view.bounds());
            Shown { web, _links: links, loaded: Default::default() }
        });
        self.view.setHidden(false);
        // SAFETY: main-thread web view calls.
        unsafe {
            shown.web.setPageZoom(zoom);
            let wanted = (tab.to_owned(), source.to_owned(), folder.map(Path::to_owned));
            if shown.loaded == wanted {
                return;
            }
            shown.loaded = wanted;
            let page = markdown::page(&markdown::render(source), folder);
            let base = folder.and_then(Path::to_str).map(|p| NSURL::fileURLWithPath_isDirectory(&ns(p), true));
            shown.web.loadHTMLString_baseURL(&ns(&page), base.as_deref());
        }
    }

    pub fn set_zoom(&self, zoom: f64) {
        if let Some(shown) = self.shown.borrow().as_ref() {
            // SAFETY: main-thread web view call.
            unsafe { shown.web.setPageZoom(zoom) };
        }
    }

    pub fn web_view(&self) -> Option<Retained<NSView>> {
        use objc2::Message;
        self.shown.borrow().as_ref().map(|s| s.web.retain().into_super())
    }
}
