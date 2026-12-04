//! `crewboard maintainer add|remove|list` (spec/security-details#maintainers).
//!
//! The root owner adds a person to the maintainer group, or ends the power of one, with a
//! headerless comment in the registry issue: `/crew maintainer add <login> id=<user id>` and
//! `/crew maintainer remove <login> id=<user id>`. `add` reads the user id of the login from
//! GitHub and pins it: the id is the person, so a renamed account keeps its power and a new
//! account with the old login never counts. `remove` also writes `until=<time of the remove>`
//! into the add comment, so a deleted remove comment does not give the power back. Only the
//! token of the root owner may run `add` and `remove` (`maintainer-needs-root-owner`). `list`
//! only reads.

use super::{Backend, Ctx, Global, load_world, require_root_owner, resolve_board_config};
use crate::backend::identity::Identity;
use crate::backend::optional;
use crate::base::ids;
use crate::clock::format_ts;
use crate::error::{CbError, CbResult};
use crate::feed;
use crate::owner_cmd::{maintainer_add_until_text, maintainer_text};
use crate::state::StateCache;

/// Why `login` may not become a maintainer, before any read of the user: the root owner, the
/// shared agent account, or the account of an agent of the registry (agents may not act as a
/// maintainer). Pure.
pub fn refuse_login(
    cfg: &crate::config::BoardConfig,
    reg: &crate::registry::Registry,
    login: &str,
) -> Option<String> {
    if crate::base::Login::of(login).is(&cfg.owner_login) {
        return Some(format!("{login} is the root owner already"));
    }
    if cfg
        .crew_login
        .as_deref()
        .is_some_and(|c| crate::base::Login::of(c).is(login))
    {
        return Some(format!(
            "{login} is the shared agent account (crew_login); agents may not act as a maintainer"
        ));
    }
    reg.agents
        .values()
        .find(|a| {
            a.join
                .as_ref()
                .is_some_and(|j| crate::base::Login::of(&j.login).is(login))
        })
        .map(|a| {
            format!(
                "{login} is the account of the agent {}; agents may not act as a maintainer. A person who runs an agent under their own account cannot be a maintainer",
                a.name
            )
        })
}

fn refused(rule: crate::base::ids::RuleId, m: String) -> CbError {
    CbError::refused(rule, m)
}

/// `maintainer add <login>`: read the user id, check the login, post the add comment.
pub fn add(g: &Global, login: &str) -> CbResult<String> {
    let cfg = resolve_board_config(g)?;
    let backend = Backend::owner()?;
    require_root_owner(backend.client(), &cfg, "adds a maintainer")?;
    let ctx = Ctx::load(backend, cfg, g.dir()?)?;
    let world = load_world(&ctx, &[], &mut StateCache::default())?;
    if let Some(why) = refuse_login(&ctx.cfg, &world.reg, login) {
        return Err(refused(ids::MAINTAINER_LOGIN_REFUSED, why));
    }
    if ctx
        .cfg
        .maintainers()
        .active(crate::clock::now_epoch())
        .any(|m| crate::base::Login::of(&m.login).is(login))
    {
        return Err(refused(
            ids::MAINTAINER_LOGIN_REFUSED,
            format!("{login} is a maintainer already (`crewboard maintainer list`)"),
        ));
    }
    let user = optional(ctx.client().account(login))?.ok_or_else(|| {
        refused(
            ids::MAINTAINER_LOGIN_REFUSED,
            format!("GitHub knows no account {login}"),
        )
    })?;
    if user.kind.as_deref() != Some("User") {
        return Err(refused(
            ids::MAINTAINER_LOGIN_REFUSED,
            format!(
                "{login} is no user account (type {}); a maintainer is a person",
                user.kind.as_deref().unwrap_or("unknown")
            ),
        ));
    }
    let id = user.id.ok_or_else(|| {
        refused(
            ids::MAINTAINER_LOGIN_REFUSED,
            format!("GitHub names no user id for {login}"),
        )
    })?;
    if ctx.cfg.owner_id == Some(id) {
        return Err(refused(
            ids::MAINTAINER_LOGIN_REFUSED,
            format!("{login} has the pinned user id {id} of the root owner already"),
        ));
    }
    let text = maintainer_text(true, login, id);
    let (cid, url) =
        feed::post_comment(ctx.client(), ctx.main_repo(), ctx.cfg.registry_issue, &text)?;
    Ok(format!(
        "{text} (comment {cid}, {url})\n{login} is a maintainer from now on: one maintainer is enough for each owner act but init, the maintainer list, the coordinator role and a merge of a trust-root path. Give the person Write access to the repos and the board\n"
    ))
}

/// `maintainer remove <login>`: post the remove comment for the open stretch of the login.
pub fn remove(g: &Global, login: &str) -> CbResult<String> {
    let cfg = resolve_board_config(g)?;
    let backend = Backend::owner()?;
    require_root_owner(backend.client(), &cfg, "removes a maintainer")?;
    let ctx = Ctx::load(backend, cfg, g.dir()?)?;
    load_world(&ctx, &[], &mut StateCache::default())?;
    let group = ctx.cfg.maintainers();
    let Some(m) = group
        .active(crate::clock::now_epoch())
        .find(|m| crate::base::Login::of(&m.login).is(login))
        .cloned()
    else {
        return Err(refused(
            ids::MAINTAINER_NOT_LISTED,
            format!("{login} is not a maintainer now (`crewboard maintainer list`)"),
        ));
    };
    // the remove copies the pinned id of the add
    let text = maintainer_text(false, &m.login, m.id);
    let (cid, url, created) =
        feed::post_comment_at(ctx.client(), ctx.main_repo(), ctx.cfg.registry_issue, &text)?;
    let done = format!(
        "{text} (comment {cid}, {url})\nthe comments of {login} from now on do not count, also a reject or a stop; its past acts stay. Also remove the repo and board access of the person\n"
    );
    // the end also in the add comment: a deleted remove comment then gives no power back
    let until = created.map(format_ts);
    let add = maintainer_add_until_text(
        &m.login,
        m.id,
        until
            .as_deref()
            .unwrap_or(&format!("<the created_at of comment {cid}>")),
    );
    let failed = match (m.add_comment, &until) {
        (0, _) => format!(
            "crewboard does not know the add comment of {login} (`/crew maintainer add {} id={}`)",
            m.login, m.id
        ),
        (_, None) => format!("GitHub gave no created_at for the remove comment {cid}"),
        (n, Some(_)) => match feed::edit_comment(ctx.client(), ctx.main_repo(), n, &add) {
            Ok(()) => return Ok(format!("{done}add comment {n} now reads: {add}\n")),
            Err(e) => format!("the edit of the add comment {n} failed: {e}"),
        },
    };
    let which = if m.add_comment > 0 {
        format!("the add comment {}", m.add_comment)
    } else {
        format!("your add comment of {login}")
    };
    // exit 4: the remove counts, but a person must finish the add comment by hand
    Err(CbError::config(format!(
        "{done}the remove is posted, but {failed}. Replace the body of {which} in the registry issue with exactly this text (replace, do not append, also when an edit seems to have landed):\n  {add}\nUntil then an account with Write access that deletes or edits the remove comment {cid} gives {login} the power back"
    )))
}

/// `maintainer list`: the root owner, the maintainers now and the removed ones.
pub fn list(g: &Global) -> CbResult<String> {
    let cfg = resolve_board_config(g)?;
    let ctx = Ctx::load(Backend::owner()?, cfg, g.dir()?)?;
    load_world(&ctx, &[], &mut StateCache::default())?;
    let group = ctx.cfg.maintainers();
    let now = crate::clock::now_epoch();
    let mut out = format!("root owner: {}\n", group.root());
    for m in group.active(now) {
        out.push_str(&format!(
            "maintainer: {} (id {}, since {})\n",
            m.login,
            m.id,
            format_ts(m.since)
        ));
    }
    for m in group.removed(now) {
        out.push_str(&format!(
            "removed: {} (id {}, from {} until {})\n",
            m.login,
            m.id,
            format_ts(m.since),
            format_ts(m.until.unwrap_or(m.since))
        ));
    }
    Ok(out)
}
