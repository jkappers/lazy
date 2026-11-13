//! Signing in, and creating an account where the server takes them.
//!
//! The forms are drawn once and left alone while the person types; only the line under them
//! ([`status`]) changes as the request goes and comes back.

use lazy_client_core::{ClientCore, InvitationCheck, SessionPhase};
use lazy_protocol::{InvitationKind, ServerRegistration};

use super::html::{esc, in_shell, push};
use super::{AuthPath, Setup};

/// Which paths the server offers: joining takes an invitation (or an open server); creating
/// takes an open server or the setup code.
fn offers(core: &ClientCore) -> (bool, bool) {
    let Some(facts) = core.server_facts() else {
        // An older server, or one not heard from yet: offer both and let the server decide.
        return (true, true);
    };
    match facts.registration {
        ServerRegistration::Closed => (false, false),
        ServerRegistration::InviteOnly => (true, facts.setup_code_required),
        _ => (true, true),
    }
}

fn paths(path: AuthPath, join: bool, create: bool) -> String {
    let mut out =
        String::from("<div class=\"paths\" role=\"group\" aria-label=\"What do you want to do?\">");
    let mut tab = |target: AuthPath, action: &str, label: &str| {
        push!(
            out,
            "<button type=\"button\" data-action=\"{action}\" aria-pressed=\"{}\">{label}</button>",
            path == target
        );
    };
    tab(AuthPath::SignIn, "path-sign-in", "Sign in");
    if join {
        tab(AuthPath::Join, "path-join", "Join a team");
    }
    if create {
        tab(AuthPath::Create, "path-create", "Start a team");
    }
    out.push_str("</div>");
    out
}

/// The sign-in screen: sign in, join a workspace with an invitation, or start one.
pub(crate) fn form(core: &ClientCore, path: AuthPath, invite: &str) -> String {
    let (join, create) = offers(core);
    let path = match path {
        AuthPath::Join if !join => AuthPath::SignIn,
        AuthPath::Create if !create => AuthPath::SignIn,
        other => other,
    };
    let facts = core.server_facts();
    let setup_code = facts.is_some_and(|facts| facts.setup_code_required);
    let mut out =
        String::from("<div class=\"signin\"><div class=\"card\"><div class=\"brand\">Lazy</div>");
    if join || create {
        out.push_str(&paths(path, join, create));
    }
    let account_fields = |out: &mut String| {
        out.push_str("<label>Your name<input name=\"display_name\" autocomplete=\"name\" required maxlength=\"80\"></label>");
        out.push_str("<div class=\"field\"><label>Username<input name=\"username\" autocomplete=\"username\" required autocapitalize=\"none\" spellcheck=\"false\" aria-describedby=\"username-hint\"></label><span class=\"field-hint\" id=\"username-hint\">Letters and numbers. This is how you sign in.</span></div>");
        out.push_str("<div class=\"field\"><label>Password<input name=\"password\" type=\"password\" autocomplete=\"new-password\" required minlength=\"8\" aria-describedby=\"password-hint\"></label><span class=\"field-hint\" id=\"password-hint\">At least 8 characters.</span></div>");
    };
    match path {
        AuthPath::Join => {
            out.push_str("<h1>Join your team</h1><p class=\"lede\">Paste the invite code or open the invite link someone sent you. We'll show you who invited you before you pick a password.</p>");
            out.push_str("<form id=\"register-form\" autocomplete=\"on\">");
            push!(
                out,
                "<div class=\"field\"><label>Invite code<input id=\"invite-code\" name=\"invite_code\" value=\"{}\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\" required aria-describedby=\"invite-preview\"></label></div>",
                esc(invite)
            );
            out.push_str("<div id=\"invite-preview\" class=\"invite-preview\" role=\"status\" aria-live=\"polite\"></div>");
            account_fields(&mut out);
            out.push_str("<div id=\"signin-status\" class=\"form-status\" role=\"status\"></div>");
            out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"signin-submit\">Join team</button></form>");
            out.push_str("<p class=\"switch\">Already have an account? <button type=\"button\" class=\"link\" data-action=\"path-sign-in\">Sign in</button></p>");
            out.push_str("<p class=\"fine\">No code? Ask a team admin to send you an invite link. They make one under Invitations.</p>");
        }
        AuthPath::Create => {
            out.push_str("<h1>Start your team</h1><p class=\"lede\">Make your account first. You'll be the owner, then you can name the team and invite people.</p>");
            out.push_str("<form id=\"create-form\" autocomplete=\"on\">");
            account_fields(&mut out);
            if setup_code {
                out.push_str("<div class=\"field\"><label>Setup code<input name=\"invite_code\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\" required aria-describedby=\"setup-hint\"></label><span class=\"field-hint\" id=\"setup-hint\">Printed by the server when it first started. It proves you run this server.</span></div>");
            }
            out.push_str("<div id=\"signin-status\" class=\"form-status\" role=\"status\"></div>");
            out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"signin-submit\">Create account</button></form>");
            out.push_str("<p class=\"switch\">Joining a team someone invited you to? <button type=\"button\" class=\"link\" data-action=\"path-join\">Use your invite code</button></p>");
        }
        AuthPath::SignIn => {
            out.push_str("<h1>Sign in</h1><form id=\"signin-form\" autocomplete=\"on\">");
            // The hint stays outside the label, or it becomes part of the field's name for screen readers.
            out.push_str("<div class=\"field\"><label>Username<input name=\"username\" autocomplete=\"username\" required autocapitalize=\"none\" spellcheck=\"false\" autofocus aria-describedby=\"username-hint\"></label><span class=\"field-hint\" id=\"username-hint\">The username you picked when you joined, not your email.</span></div>");
            out.push_str("<label>Password<input name=\"password\" type=\"password\" autocomplete=\"current-password\" required></label>");
            out.push_str("<div id=\"signin-status\" class=\"form-status\" role=\"status\"></div>");
            out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"signin-submit\">Sign in</button></form>");
            if join || create {
                out.push_str("<p class=\"fine\">New here? Choose <strong>Join a team</strong> if someone invited you, or <strong>Start a team</strong> to set one up.</p>");
            } else {
                out.push_str("<p class=\"fine\">This server isn't taking new accounts. Ask an admin to add you.</p>");
            }
        }
    }
    if in_shell() {
        out.push_str("<p class=\"switch\"><button type=\"button\" class=\"link\" data-action=\"change-server\">Change server</button></p>");
        out.push_str("<p class=\"fine\">For drop-ins, use Lazy on a computer.</p></div></div>");
    } else {
        out.push_str(
            "<p class=\"fine\">Lazy in your browser. For drop-ins, use the Lazy app.</p></div></div>",
        );
    }
    out
}

/// What the invite code in the field is for, before the person chooses a password.
pub(crate) fn invite_preview(core: &ClientCore) -> String {
    match core.invitation_check() {
        InvitationCheck::Idle | InvitationCheck::Unchecked => String::new(),
        InvitationCheck::Checking => "<span class=\"muted\">Checking the code…</span>".to_owned(),
        InvitationCheck::Valid(preview) => match preview.kind {
            InvitationKind::Setup => {
                "<div class=\"invite-card\"><strong>This is the setup code.</strong> The account you make becomes the owner. Use <em>Start a team</em> for this.</div>"
                    .to_owned()
            }
            _ => {
                let mut out = format!(
                    "<div class=\"invite-card\"><strong>You're invited to {}</strong>",
                    esc(&preview.workspace_name)
                );
                if let Some(inviter) = &preview.inviter {
                    push!(out, "<br>Invited by {}", esc(inviter.as_str()));
                }
                if preview.member_count > 0 {
                    push!(
                        out,
                        "<br><span class=\"muted\">{} {} already here</span>",
                        preview.member_count,
                        if preview.member_count == 1 { "person" } else { "people" }
                    );
                }
                out.push_str("</div>");
                out
            }
        },
        InvitationCheck::Invalid => "<span class=\"error\">That code isn't valid. It may have expired, been used up, or been revoked. Ask for a new one.</span>".to_owned(),
        InvitationCheck::Closed => "<span class=\"error\">This server isn't taking new accounts. Ask an admin to add you.</span>".to_owned(),
        InvitationCheck::Failed(_) => "<span class=\"error\">Couldn't check the code. You can still try to join.</span>".to_owned(),
    }
}

/// Signed in, but in no workspace yet: enter a code, or sign out.
pub(crate) fn no_workspace() -> String {
    let mut out =
        String::from("<div class=\"signin\"><div class=\"card\"><div class=\"brand\">Lazy</div>");
    out.push_str("<h1>Join a team</h1><p class=\"lede\">You're signed in, but you're not in a team on this server yet. Enter the invite code or paste the invite link someone sent you.</p>");
    out.push_str("<form id=\"join-form\"><label>Invite code<input name=\"code\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\" required autofocus></label>");
    out.push_str("<div id=\"join-status\" class=\"form-status\" role=\"status\"></div>");
    out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"join-submit\">Join team</button></form>");
    out.push_str("<p class=\"fine\">No code? Ask a team admin to send you an invite link. They make one under Invitations.</p>");
    out.push_str("<p class=\"switch\"><button type=\"button\" class=\"link\" data-action=\"sign-out\">Sign out</button></p></div></div>");
    out
}

/// The steps after a workspace owner makes an account: name the team, then invite people.
pub(crate) fn setup(step: Setup, link: Option<&str>) -> String {
    let mut out =
        String::from("<div class=\"signin\"><div class=\"card\"><div class=\"brand\">Lazy</div>");
    match step {
        Setup::Name => {
            out.push_str("<h1>Name your team</h1><p class=\"lede\">Step 1 of 2. This is what everyone sees at the top of the sidebar. You can change it later.</p>");
            out.push_str("<form id=\"setup-name-form\"><label>Team name<input name=\"workspace_name\" required maxlength=\"80\" autofocus placeholder=\"Acme Inc.\"></label>");
            out.push_str("<div id=\"setup-status\" class=\"form-status\" role=\"status\"></div>");
            out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"setup-submit\">Continue</button></form>");
            out.push_str("<p class=\"switch\"><button type=\"button\" class=\"link\" data-action=\"setup-skip\">Skip for now</button></p>");
        }
        Setup::Invite => {
            out.push_str("<h1>Invite your team</h1><p class=\"lede\">Step 2 of 2. Send this link to the people you want here. It works for 7 days and they pick their own password.</p>");
            match link {
                Some(link) => push!(
                    out,
                    "<div class=\"stack\"><input id=\"invite-link\" readonly value=\"{0}\" aria-label=\"Invite link\"><button type=\"button\" class=\"primary wide\" data-action=\"copy-invite\" data-text=\"{0}\">Copy link</button></div>",
                    esc(link)
                ),
                None => out.push_str("<div id=\"setup-status\" class=\"form-status\" role=\"status\">Making your link…</div>"),
            }
            out.push_str("<p class=\"switch\"><button type=\"button\" class=\"link\" data-action=\"setup-skip\">Go to your team</button></p>");
        }
    }
    out.push_str("</div></div>");
    out
}

/// The line under the form: the last failure, or that the request is on its way.
pub(crate) fn status(core: &ClientCore) -> (String, bool) {
    match core.phase() {
        SessionPhase::SigningIn => ("Signing in…".to_owned(), true),
        SessionPhase::SignedOut {
            last_error: Some(error),
        } => (
            format!("<span class=\"error\">{}</span>", esc(error)),
            false,
        ),
        _ => (String::new(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lazy_client_core::{Input, StartupState};

    #[test]
    fn only_a_phone_app_offers_to_change_server() {
        let mut core = ClientCore::new();
        core.handle(Input::Started(StartupState::default()));
        assert!(!form(&core, AuthPath::SignIn, "").contains("change-server"));
        assert!(form(&core, AuthPath::SignIn, "").contains("in your browser"));
        crate::view::html::set_in_shell(true);
        let html = form(&core, AuthPath::SignIn, "");
        crate::view::html::set_in_shell(false);
        assert!(html.contains("data-action=\"change-server\""));
        assert!(!html.contains("in your browser"));
    }

    fn facts(
        registration: ServerRegistration,
        setup_code_required: bool,
    ) -> lazy_client_core::ServerFacts {
        lazy_client_core::ServerFacts {
            registration,
            setup_code_required,
        }
    }

    fn core_with(facts: Option<lazy_client_core::ServerFacts>) -> ClientCore {
        let mut core = ClientCore::new();
        core.handle(Input::Started(StartupState::default()));
        core.handle(Input::ServerFacts {
            url: core.server().url.clone(),
            facts,
        });
        core
    }

    #[test]
    fn an_open_server_offers_all_three_paths() {
        let core = core_with(Some(facts(ServerRegistration::Open, false)));
        let html = form(&core, AuthPath::SignIn, "");
        assert!(html.contains("id=\"signin-form\""));
        assert!(html.contains("data-action=\"path-join\""));
        assert!(html.contains("data-action=\"path-create\""));
        assert!(form(&core, AuthPath::Join, "").contains("Invite code"));
        let create = form(&core, AuthPath::Create, "");
        assert!(create.contains("id=\"create-form\""));
        assert!(!create.contains("Setup code"));
    }

    #[test]
    fn a_closed_server_only_signs_in() {
        let core = core_with(Some(facts(ServerRegistration::Closed, false)));
        let html = form(&core, AuthPath::Join, "");
        assert!(html.contains("id=\"signin-form\""), "{html}");
        assert!(!html.contains("path-join") && !html.contains("path-create"));
        assert!(html.contains("isn't taking new accounts"));
    }

    #[test]
    fn an_invite_only_server_cannot_start_a_team_without_the_setup_code() {
        let core = core_with(Some(facts(ServerRegistration::InviteOnly, false)));
        let html = form(&core, AuthPath::Create, "");
        assert!(html.contains("path-join") && !html.contains("path-create"));
        assert!(html.contains("id=\"signin-form\""));
        let core = core_with(Some(facts(ServerRegistration::InviteOnly, true)));
        let html = form(&core, AuthPath::Create, "");
        assert!(html.contains("Setup code"));
        assert!(html.contains("name=\"invite_code\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\" required"));
    }

    #[test]
    fn the_join_form_carries_a_code_from_the_link() {
        let core = core_with(None);
        let html = form(&core, AuthPath::Join, "ABC-123");
        assert!(html.contains("value=\"ABC-123\""));
        assert!(html.contains("id=\"invite-preview\""));
    }

    #[test]
    fn the_setup_steps_name_then_invite() {
        assert!(setup(Setup::Name, None).contains("id=\"setup-name-form\""));
        let html = setup(Setup::Invite, Some("https://x.test/web/?invite=ABC"));
        assert!(html.contains("data-action=\"copy-invite\""));
        assert!(html.contains("?invite=ABC"));
        assert!(setup(Setup::Invite, None).contains("Making your link"));
    }

    #[test]
    fn someone_with_no_team_can_enter_a_code_or_sign_out() {
        let html = no_workspace();
        assert!(html.contains("id=\"join-form\""));
        assert!(html.contains("data-action=\"sign-out\""));
    }

    #[test]
    fn a_failed_sign_in_says_why() {
        let mut core = ClientCore::new();
        core.handle(Input::Started(StartupState::default()));
        core.handle(Input::SignIn {
            username: "ada".into(),
            password: "correct horse battery".into(),
        });
        assert_eq!(status(&core), ("Signing in…".to_owned(), true));
        core.handle(Input::AuthFailed(lazy_client_core::RequestError::Rejected(
            lazy_protocol::ApiError::new(
                lazy_protocol::ErrorCode::InvalidCredentials,
                "wrong username or password",
            ),
        )));
        let (html, busy) = status(&core);
        assert!(!busy);
        assert!(html.contains("class=\"error\""), "{html}");
    }
}
