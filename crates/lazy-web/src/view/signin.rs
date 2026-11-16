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

/// The top of every card: Moss, the wordmark and the line the brand answers to. Moss is a
/// companion to the message, so it has an empty `alt`, and it steps aside on short screens.
fn masthead(moss: Option<&str>) -> String {
    let moss = moss.map_or_else(String::new, |file| {
        format!("<img class=\"moss\" src=\"{file}\" alt=\"\" width=\"104\" height=\"104\">")
    });
    format!(
        "<main class=\"signin\"><div class=\"card\"><header class=\"masthead\">{moss}<div class=\"brand\" id=\"signin-brand\">Lazy</div><p class=\"tagline\">Good work. Easy conversation.</p></header>"
    )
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
        tab(AuthPath::Join, "path-join", "Join");
    }
    if create {
        tab(AuthPath::Create, "path-create", "Create");
    }
    out.push_str("</div>");
    out
}

/// A labelled password field with an eye button: hold it to see the password, let go to hide it.
/// The button sits beside the label, not inside it, so it stays out of the field's name.
pub(crate) fn password_field(label: &str, name: &str, autocomplete: &str, extra: &str) -> String {
    format!(
        "<div class=\"pw\"><label>{label}<input name=\"{name}\" type=\"password\" autocomplete=\"{autocomplete}\" required {extra}></label><button type=\"button\" class=\"pw-eye\" data-reveal aria-pressed=\"false\" aria-label=\"Hold to show {}\">{}</button></div>",
        label.to_lowercase(),
        super::icons::icon("eye")
    )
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
    // Signing in is the common case: it goes straight to the form, without Moss.
    let mut out = masthead((path != AuthPath::SignIn).then_some("moss-welcome.webp"));
    if join || create {
        out.push_str(&paths(path, join, create));
    }
    let account_fields = |out: &mut String| {
        out.push_str("<label>Your name<input name=\"display_name\" autocomplete=\"name\" required maxlength=\"80\"></label>");
        out.push_str("<div class=\"field\"><label>Username<input name=\"username\" autocomplete=\"username\" required autocapitalize=\"none\" spellcheck=\"false\" aria-describedby=\"username-hint\"></label><span class=\"field-hint\" id=\"username-hint\">Letters and numbers. This is how you sign in.</span></div>");
        out.push_str("<div class=\"field\">");
        out.push_str(&password_field(
            "Password",
            "password",
            "new-password",
            "minlength=\"8\" aria-describedby=\"password-hint\"",
        ));
        out.push_str(
            "<span class=\"field-hint\" id=\"password-hint\">At least 8 characters.</span></div>",
        );
    };
    match path {
        AuthPath::Join => {
            // A code that came in on a link is an invitation, not a form to fill in.
            let (title, lede) = if invite.is_empty() {
                (
                    "Join a workspace",
                    "Paste the invite code or open the invite link someone sent you. We'll show you who invited you before you pick a password.",
                )
            } else {
                (
                    "You're invited",
                    "Check the workspace below, then make your account to join.",
                )
            };
            push!(out, "<h1>{title}</h1><p class=\"lede\">{lede}</p>");
            out.push_str("<form id=\"register-form\" autocomplete=\"on\">");
            push!(
                out,
                "<div class=\"field\"><label>Invite code<input id=\"invite-code\" name=\"invite_code\" value=\"{}\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\" required aria-describedby=\"invite-preview\"></label></div>",
                esc(invite)
            );
            out.push_str("<div id=\"invite-preview\" class=\"invite-preview\" role=\"status\" aria-live=\"polite\"></div>");
            account_fields(&mut out);
            out.push_str("<div id=\"signin-status\" class=\"form-status\" role=\"status\"></div>");
            out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"signin-submit\">Join workspace</button></form>");
            out.push_str("<p class=\"switch\">Already have an account? <button type=\"button\" class=\"link\" data-action=\"path-sign-in\">Sign in</button></p>");
            out.push_str("<p class=\"fine\">No code? Ask an admin to send you an invite link.</p>");
        }
        AuthPath::Create => {
            out.push_str("<h1>Create your account</h1><p class=\"lede\">Step 1 of 3. You'll own the new workspace. Next you'll name it, then invite people.</p>");
            out.push_str("<form id=\"create-form\" autocomplete=\"on\">");
            account_fields(&mut out);
            if setup_code {
                out.push_str("<div class=\"field\"><label>Setup code<input name=\"invite_code\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\" required aria-describedby=\"setup-hint\"></label><span class=\"field-hint\" id=\"setup-hint\">Printed by the server when it first started. It proves you run this server.</span></div>");
            }
            out.push_str("<div id=\"signin-status\" class=\"form-status\" role=\"status\"></div>");
            out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"signin-submit\">Create account</button></form>");
            out.push_str("<p class=\"switch\">Got an invite? <button type=\"button\" class=\"link\" data-action=\"path-join\">Join with your code</button></p>");
        }
        AuthPath::SignIn => {
            out.push_str("<h1>Welcome back</h1><form id=\"signin-form\" autocomplete=\"on\">");
            // The hint stays outside the label, or it becomes part of the field's name for screen readers.
            out.push_str("<div class=\"field\"><label>Username<input name=\"username\" autocomplete=\"username\" required autocapitalize=\"none\" spellcheck=\"false\" autofocus aria-describedby=\"username-hint\"></label><span class=\"field-hint\" id=\"username-hint\">The username you picked when you joined, not your email.</span></div>");
            out.push_str(&password_field(
                "Password",
                "password",
                "current-password",
                "",
            ));
            out.push_str("<div id=\"signin-status\" class=\"form-status\" role=\"status\"></div>");
            out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"signin-submit\">Sign in</button></form>");
            if !(join || create) {
                out.push_str("<p class=\"fine\">This server isn't taking new accounts. Ask an admin to add you.</p>");
            }
        }
    }
    if in_shell() {
        out.push_str("<p class=\"switch\"><button type=\"button\" class=\"link\" data-action=\"change-server\">Change server</button></p>");
        out.push_str("<p class=\"fine\">Lazy also runs on a computer.</p></div></main>");
    } else {
        out.push_str(
            "<p class=\"fine\">You're using Lazy in your browser. There are desktop and phone apps too.</p></div></main>",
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
                "<div class=\"invite-card\"><strong>This is the setup code.</strong> The account you make becomes the owner. Use <em>Create</em> for this.</div>"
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
        InvitationCheck::TooMany => "<span class=\"error\">Too many code checks. Wait a moment and try again.</span>".to_owned(),
        InvitationCheck::Failed(_) => "<span class=\"error\">Couldn't check the code. You can still try to join.</span>".to_owned(),
    }
}

/// Signed in, but in no workspace yet: enter a code, or sign out.
pub(crate) fn no_workspace() -> String {
    let mut out = masthead(Some("moss-welcome.webp"));
    out.push_str("<h1>Join a workspace</h1><p class=\"lede\">You're signed in, but you're not in a workspace on this server yet. Enter the invite code or paste the invite link someone sent you.</p>");
    out.push_str("<form id=\"join-form\"><label>Invite code<input name=\"code\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\" required autofocus></label>");
    out.push_str("<div id=\"join-status\" class=\"form-status\" role=\"status\"></div>");
    out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"join-submit\">Join workspace</button></form>");
    out.push_str("<p class=\"fine\">No code? Ask an admin to send you an invite link.</p>");
    out.push_str("<p class=\"switch\"><button type=\"button\" class=\"link\" data-action=\"sign-out\">Sign out</button></p></div></main>");
    out
}

/// The steps after a workspace owner makes an account: name the team, then invite people.
pub(crate) fn setup(step: Setup, link: Option<&str>, emailed: &[super::Emailed]) -> String {
    let mut out = masthead(Some(match step {
        Setup::Name => "moss-welcome.webp",
        Setup::Invite => "moss-celebrate.webp",
    }));
    match step {
        Setup::Name => {
            out.push_str("<h1>Name your workspace</h1><p class=\"lede\">Step 2 of 3. This is what everyone sees at the top of the sidebar. You can change it later.</p>");
            out.push_str("<form id=\"setup-name-form\"><label>Workspace name<input name=\"workspace_name\" required maxlength=\"80\" autofocus placeholder=\"Acme Inc.\"></label>");
            out.push_str("<div id=\"setup-status\" class=\"form-status\" role=\"status\"></div>");
            out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"setup-submit\">Continue</button></form>");
            out.push_str("<p class=\"switch\"><button type=\"button\" class=\"link\" data-action=\"setup-skip\">Skip for now</button></p>");
        }
        Setup::Invite => {
            out.push_str("<h1>Invite people</h1><p class=\"lede\">Step 3 of 3. Email an invite, or send a link yourself. Links work for 7 days and people pick their own password.</p>");
            out.push_str("<form id=\"setup-email-form\" class=\"stack\"><label>Email an invite<input type=\"email\" name=\"email\" required maxlength=\"254\" autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" placeholder=\"teammate@example.com\"></label>");
            out.push_str("<button type=\"submit\" class=\"primary wide\" id=\"setup-email-submit\">Send invite</button></form>");
            out.push_str("<div id=\"setup-status\" class=\"form-status\" role=\"status\"></div>");
            if !emailed.is_empty() {
                out.push_str("<ul class=\"emailed\">");
                for item in emailed {
                    if item.sent {
                        push!(out, "<li>Sent to {}</li>", esc(&item.email));
                    } else {
                        push!(
                            out,
                            "<li>Couldn't email {0}. Send them this link yourself:<div class=\"stack\"><input readonly value=\"{1}\" aria-label=\"Invite link for {0}\"><button type=\"button\" data-action=\"copy-invite\" data-text=\"{1}\">Copy link</button></div></li>",
                            esc(&item.email),
                            esc(&item.link)
                        );
                    }
                }
                out.push_str("</ul>");
            }
            out.push_str("<p class=\"fine\">Or send this link to as many people as you like.</p>");
            match link {
                Some(link) => push!(
                    out,
                    "<div class=\"stack\"><input id=\"invite-link\" readonly value=\"{0}\" aria-label=\"Invite link\"><button type=\"button\" class=\"primary wide\" data-action=\"copy-invite\" data-text=\"{0}\">Copy link</button></div>",
                    esc(link)
                ),
                None => out.push_str("<p class=\"fine\">Making your link…</p>"),
            }
            out.push_str("<p class=\"switch\"><button type=\"button\" class=\"link\" data-action=\"setup-skip\">Go to your workspace</button></p>");
        }
    }
    out.push_str("</div></main>");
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
        assert!(setup(Setup::Name, None, &[]).contains("id=\"setup-name-form\""));
        let html = setup(Setup::Invite, Some("https://x.test/web/?invite=ABC"), &[]);
        assert!(html.contains("data-action=\"copy-invite\""));
        assert!(html.contains("?invite=ABC"));
        assert!(html.contains("id=\"setup-email-form\""));
        assert!(setup(Setup::Invite, None, &[]).contains("Making your link"));
    }

    #[test]
    fn emailed_invites_are_listed_and_a_failed_one_offers_its_link() {
        let item = |email: &str, sent| super::super::Emailed {
            id: lazy_domain::InvitationId::generate(),
            email: email.to_owned(),
            sent,
            link: "https://x.test/web/?invite=ONE".to_owned(),
        };
        let html = setup(
            Setup::Invite,
            Some("https://x.test/web/?invite=MANY"),
            &[item("a@x.test", true), item("<b>@x.test", false)],
        );
        assert!(html.contains("Sent to a@x.test"));
        assert!(html.contains("Couldn't email &lt;b&gt;@x.test"), "{html}");
        assert!(html.contains("?invite=ONE") && html.contains("?invite=MANY"));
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
