use trug_manual::Manual;

/// What the address names. Routes live in the hash, since GitHub Pages has
/// no fallback for other paths: `#/` is the landing page, `#install` one of
/// its sections, `#/manual/<page>` a manual page and `#/manual/<page>#<id>`
/// a heading on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Home {
        anchor: Option<String>,
    },
    Manual {
        page: String,
        anchor: Option<String>,
    },
}

impl Route {
    pub fn parse(hash: &str) -> Self {
        let hash = hash.strip_prefix('#').unwrap_or(hash);

        let Some(path) = hash.strip_prefix('/') else {
            let anchor = (!hash.is_empty()).then(|| hash.to_owned());
            return Route::Home { anchor };
        };

        let Some(rest) = path.strip_prefix("manual/") else {
            return Route::Home { anchor: None };
        };

        let (page, anchor) = match rest.split_once('#') {
            Some((page, anchor)) => (page, Some(anchor.to_owned())),
            None => (rest, None),
        };

        Route::Manual {
            page: page.to_owned(),
            anchor,
        }
    }

    pub fn anchor(&self) -> Option<&str> {
        match self {
            Route::Home { anchor } | Route::Manual { anchor, .. } => anchor.as_deref(),
        }
    }

    /// The window's title, once `manual` has loaded.
    pub fn title(&self, manual: Option<&Manual>) -> String {
        match self {
            Route::Home { .. } => String::from("trug: build Rust apps for the browser"),
            Route::Manual { page, .. } => match manual.map(|m| m.page(page)) {
                Some(Some(page)) => format!("{} · trug manual", page.title),
                Some(None) => String::from("Not found · trug manual"),
                None => String::from("trug manual"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Route;

    #[test]
    fn parses() {
        assert_eq!(Route::parse(""), Route::Home { anchor: None });
        assert_eq!(
            Route::parse("#install"),
            Route::Home {
                anchor: Some("install".into())
            }
        );
        assert_eq!(
            Route::parse("#/manual/"),
            Route::Manual {
                page: String::new(),
                anchor: None
            }
        );
        assert_eq!(
            Route::parse("#/manual/reference/cli#trug-build"),
            Route::Manual {
                page: "reference/cli".into(),
                anchor: Some("trug-build".into())
            }
        );
    }
}
