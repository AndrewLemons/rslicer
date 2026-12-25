//! What people give as the place of a library, and where its files are then.

use std::fmt;
use std::path::{Path, PathBuf};

use url::Url;

/// Where a library comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Fetched as an archive. Always HTTPS, and without anything secret.
    Address(Url),
    /// Read in place.
    Folder(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AddressError {
    #[error("`{0}` is neither a folder nor an address such as https://github.com/someone/presets")]
    Unclear(String),
    #[error("libraries are only fetched over HTTPS, not {0}, so that nobody on the way can change them")]
    NotHttps(String),
    #[error(
        "the address contains a user name or a password; only libraries that everybody can read can be added"
    )]
    Credentials,
    #[error(
        "the address contains `{0}`, which looks like a key; it would be stored where others may read it"
    )]
    Secret(String),
}

/// Where to look for a library, in this order. The first that exists counts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Places {
    /// Lists of releases.
    pub indexes: Vec<Url>,
    /// The library itself.
    pub archives: Vec<Url>,
}

/// The list of releases that an address may offer.
pub(crate) const INDEX: &str = "index.toml";

/// How web services for Git name their pages and archives.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Host {
    GitHub,
    GitLab,
    /// And Gitea, which it comes from.
    Forgejo,
}

impl Source {
    /// Understands a folder, a web address, or what a Git service offers for cloning. Folders win if both fit.
    pub fn parse(text: &str) -> Result<Self, AddressError> {
        let text = text.trim();
        let unclear = || AddressError::Unclear(text.into());
        if text.is_empty() {
            return Err(unclear());
        }
        if !text.contains("://") {
            let folder = expand(text);
            if folder.is_dir() || Path::new(text).is_absolute() || text.starts_with(['.', '~']) {
                return std::path::absolute(folder).map(Self::Folder).map_err(|_| unclear());
            }
        }
        let address = match text.split_once("://") {
            Some(("https" | "HTTPS" | "git+https", rest)) => format!("https://{rest}"),
            // Whoever can clone it like this may be able to read it without a key too.
            Some(("ssh" | "git+ssh", rest)) => format!("https://{}", rest.trim_start_matches("git@")),
            Some((scheme, _)) => return Err(AddressError::NotHttps(scheme.to_uppercase())),
            None => match text.strip_prefix("git@").and_then(|rest| rest.split_once(':')) {
                Some((host, path)) => format!("https://{host}/{path}"),
                None if text.split('/').next().is_some_and(|host| host.contains('.')) => {
                    format!("https://{text}")
                }
                None => return Err(unclear()),
            },
        };
        let url = Url::parse(&address).map_err(|_| unclear())?;
        Ok(Self::Address(tidy(url)?))
    }

    pub(crate) fn places(&self) -> Places {
        match self {
            Self::Address(url) => places(url),
            Self::Folder(_) => Places::default(),
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address(url) => write!(f, "{url}"),
            Self::Folder(folder) => write!(f, "{}", folder.display()),
        }
    }
}

/// Files that people edit by hand may have `~` for the home folder.
fn expand(text: &str) -> PathBuf {
    let rest = text
        .strip_prefix('~')
        .and_then(|rest| if rest.is_empty() { Some("") } else { rest.strip_prefix('/') });
    match (rest, std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => text.into(),
    }
}

/// Refuses what must not be stored and drops what only matters to a browser.
fn tidy(mut url: Url) -> Result<Url, AddressError> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err(AddressError::Credentials);
    }
    url.set_fragment(None);
    if host(&url).is_some() && !is_file(&url) {
        // Such as `?tab=readme-ov-file`.
        url.set_query(None);
    }
    const SECRET: [&str; 8] = ["token", "key", "sig", "pass", "secret", "auth", "credential", "session"];
    let secret = url
        .query_pairs()
        .map(|(name, _)| name.to_lowercase())
        .find(|name| SECRET.iter().any(|word| name.contains(word)));
    if let Some(name) = secret {
        return Err(AddressError::Secret(name));
    }
    let path = url.path().trim_end_matches('/').trim_end_matches(".git").to_owned();
    url.set_path(&path);
    Ok(url)
}

/// Whether the address is that of a file and not of a page that leads to one.
fn is_file(url: &Url) -> bool {
    let path = url.path().to_lowercase();
    [".zip", ".tar.gz", ".tgz", INDEX].iter().any(|end| path.ends_with(end)) || path.contains("/zipball/")
}

fn host(url: &Url) -> Option<Host> {
    let name = url.host_str()?;
    let path = url.path();
    let has = |part: &str| path.contains(part);
    match name.trim_start_matches("www.") {
        "github.com" => Some(Host::GitHub),
        "gitlab.com" => Some(Host::GitLab),
        "codeberg.org" | "gitea.com" => Some(Host::Forgejo),
        _ if has("/-/") || name.starts_with("gitlab.") => Some(Host::GitLab),
        _ if has("/src/branch/") || has("/src/tag/") || has("/src/commit/") => Some(Host::Forgejo),
        _ => None,
    }
}

fn places(url: &Url) -> Places {
    if url.path().ends_with(INDEX) {
        return Places { indexes: vec![url.clone()], archives: Vec::new() };
    }
    if is_file(url) {
        return Places { indexes: Vec::new(), archives: vec![url.clone()] };
    }
    let at = |path: String| {
        let mut url = url.clone();
        url.set_path(&path);
        url
    };
    let path = url.path().trim_matches('/');
    if let Some(host) = host(url) {
        let repository = split(host, path);
        return Places {
            // Whoever names a branch or a tag wants just that.
            indexes: repository
                .filter(|(_, at)| at.is_none())
                .map(|(name, _)| at(raw_index(host, name)))
                .into_iter()
                .collect(),
            archives: repository
                .map(|(name, version)| at(archive(host, name, version)))
                .into_iter()
                .collect(),
        };
    }
    // A folder on some server, or a Git service that does not show which one it is.
    let archives = if path.split('/').count() >= 2 {
        [Host::Forgejo, Host::GitLab].map(|host| at(archive(host, path, None))).into()
    } else {
        Vec::new()
    };
    Places { indexes: vec![at(format!("/{path}/{INDEX}").replace("//", "/"))], archives }
}

/// Splits the path of a page into the repository, and the branch, tag or commit that it shows.
fn split(host: Host, path: &str) -> Option<(&str, Option<&str>)> {
    let markers: &[&str] = match host {
        Host::GitHub => &["/tree/", "/commit/", "/releases/tag/"],
        Host::GitLab => &["/-/tree/", "/-/commit/", "/-/tags/", "/-/releases/"],
        Host::Forgejo => &["/src/branch/", "/src/tag/", "/src/commit/", "/commit/", "/releases/tag/"],
    };
    let found = markers.iter().find_map(|marker| path.split_once(marker));
    let name = found.map_or(path, |(name, _)| name);
    let name = match host {
        // Projects can be in groups of groups there.
        Host::GitLab => name.split_once("/-/").map_or(name, |(name, _)| name).trim_end_matches("/-"),
        // Whatever follows, such as `/releases`, is a page about the repository.
        _ => match name.match_indices('/').nth(1) {
            Some((end, _)) => &name[..end],
            None => name,
        },
    };
    let is_repository = name.split('/').filter(|part| !part.is_empty()).count() >= 2;
    is_repository.then_some((name, found.map(|(_, version)| version.trim_end_matches('/'))))
}

fn raw_index(host: Host, repository: &str) -> String {
    match host {
        Host::GitLab => format!("/{repository}/-/raw/HEAD/{INDEX}"),
        Host::GitHub | Host::Forgejo => format!("/{repository}/raw/HEAD/{INDEX}"),
    }
}

fn archive(host: Host, repository: &str, version: Option<&str>) -> String {
    let version = version.unwrap_or("HEAD");
    match host {
        Host::GitLab => {
            let name = repository.rsplit('/').next().unwrap_or(repository);
            format!("/{repository}/-/archive/{version}/{name}-{}.zip", version.replace('/', "-"))
        }
        Host::GitHub | Host::Forgejo => format!("/{repository}/archive/{version}.zip"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(text: &str) -> String {
        Source::parse(text).unwrap().to_string()
    }

    fn places(text: &str) -> (Vec<String>, Vec<String>) {
        let places = Source::parse(text).unwrap().places();
        let texts = |urls: Vec<Url>| urls.iter().map(ToString::to_string).collect();
        (texts(places.indexes), texts(places.archives))
    }

    #[test]
    fn repositories_can_be_pasted_in_many_ways() {
        for text in [
            "https://github.com/acme/presets",
            "https://github.com/acme/presets/",
            " https://github.com/acme/presets.git\n",
            "github.com/acme/presets",
            "git@github.com:acme/presets.git",
            "ssh://git@github.com/acme/presets.git",
            "git+https://github.com/acme/presets",
            "https://github.com/acme/presets?tab=readme-ov-file#how-to",
        ] {
            assert_eq!(stored(text), "https://github.com/acme/presets", "{text}");
        }
        let (index, archive) = places("github.com/acme/presets");
        assert_eq!(index, ["https://github.com/acme/presets/raw/HEAD/index.toml"]);
        assert_eq!(archive, ["https://github.com/acme/presets/archive/HEAD.zip"]);
        // A page about it.
        assert_eq!(places("https://github.com/acme/presets/releases").1, archive);
    }

    #[test]
    fn every_service_has_its_own_archives() {
        for (page, archive) in [
            ("https://github.com/a/b/tree/beta", "https://github.com/a/b/archive/beta.zip"),
            ("https://github.com/a/b/tree/work/one", "https://github.com/a/b/archive/work/one.zip"),
            ("https://github.com/a/b/releases/tag/v1.2", "https://github.com/a/b/archive/v1.2.zip"),
            ("https://github.com/a/b/commit/0123abc", "https://github.com/a/b/archive/0123abc.zip"),
            (
                "https://gitlab.com/a/sub/b/-/tree/work/one?ref_type=heads",
                "https://gitlab.com/a/sub/b/-/archive/work/one/b-work-one.zip",
            ),
            ("https://git.example.org/a/b/-/tags/v1", "https://git.example.org/a/b/-/archive/v1/b-v1.zip"),
            ("https://codeberg.org/a/b/src/branch/next", "https://codeberg.org/a/b/archive/next.zip"),
            ("https://git.example.org/a/b/src/tag/v1", "https://git.example.org/a/b/archive/v1.zip"),
        ] {
            assert_eq!(places(page), (vec![], vec![archive.into()]), "{page}");
        }
        let (index, archive) = places("https://gitlab.com/a/sub/b");
        assert_eq!(index, ["https://gitlab.com/a/sub/b/-/raw/HEAD/index.toml"]);
        assert_eq!(archive, ["https://gitlab.com/a/sub/b/-/archive/HEAD/b-HEAD.zip"]);
    }

    #[test]
    fn other_servers_have_an_index_or_a_file() {
        let (index, archives) = places("https://example.org/presets");
        assert_eq!((index, archives.len()), (vec!["https://example.org/presets/index.toml".into()], 0));
        assert_eq!(places("example.org").0, ["https://example.org/index.toml"]);
        assert_eq!(places("https://example.org/x/index.toml").0, ["https://example.org/x/index.toml"]);
        // It may be a Git service.
        let (index, archives) = places("https://git.example.org/a/b");
        assert_eq!(index, ["https://git.example.org/a/b/index.toml"]);
        assert_eq!(archives.len(), 2);
        for file in [
            "https://example.org/a.zip",
            "https://example.org/a.tar.gz?version=2",
            "https://github.com/a/b/releases/download/v1/b.tgz",
            "https://github.com/a/b/archive/refs/tags/v1.zip",
        ] {
            assert_eq!(places(file), (vec![], vec![file.into()]), "{file}");
        }
    }

    #[test]
    fn addresses_are_safe_to_store() {
        let error = |text: &str| Source::parse(text).unwrap_err();
        assert_eq!(error("http://example.org/a.zip"), AddressError::NotHttps("HTTP".into()));
        assert_eq!(error("file:///etc"), AddressError::NotHttps("FILE".into()));
        assert_eq!(error("https://me:word@example.org/a.zip"), AddressError::Credentials);
        assert_eq!(error("https://ghp_x@github.com/a/b"), AddressError::Credentials);
        assert_eq!(
            error("https://example.org/a.zip?Private_Token=1"),
            AddressError::Secret("private_token".into())
        );
        for text in ["", "presets", "a b"] {
            assert!(matches!(error(text), AddressError::Unclear(_)), "{text}");
        }
    }

    #[test]
    fn folders_are_absolute() {
        let folder = tempfile::tempdir().unwrap();
        let text = folder.path().to_str().unwrap();
        assert_eq!(Source::parse(text), Ok(Source::Folder(folder.path().into())));
        let Ok(Source::Folder(home)) = Source::parse("~/presets") else { panic!() };
        assert!(home.is_absolute() && home.ends_with("presets") && !home.starts_with("~"));
    }
}
