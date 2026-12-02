//! Pull requests on GitHub: [`Hosting`] for the client, over the typed REST calls of
//! [`super::api::pulls`].

use super::api::pulls;
use super::{Client, GhError};
use crate::backend::hosting::{Hosting, Listed, Order, Pull, PullFile, PullSummary};

impl Hosting for Client {
    fn pull(&self, repo: &str, number: u64) -> Result<Pull, GhError> {
        pulls::get(self, repo, number)
    }

    fn open_pulls(&self, repo: &str, order: Order) -> Result<Vec<PullSummary>, GhError> {
        pulls::list_open(self, repo, order)
    }

    fn find_open_pull(
        &self,
        repo: &str,
        order: Order,
        hit: &dyn Fn(&PullSummary) -> bool,
    ) -> Result<Option<PullSummary>, GhError> {
        pulls::find_open(self, repo, order, hit)
    }

    fn pull_files(
        &self,
        repo: &str,
        number: u64,
        max_pages: usize,
    ) -> Result<Listed<PullFile>, GhError> {
        pulls::files(self, repo, number, max_pages)
    }
}
