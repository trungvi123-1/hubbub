//! Signing in and creating an account.

use hubbub_protocol::{
    lang::{self, Lang},
    limits,
    text::{suggest_username, valid_username},
    user::{Join, Login, Me, Newcomer, Register, SignInOptions},
};
use leptos::{prelude::*, task::spawn_local};

use crate::{
    api, dom,
    prefs::change_lang,
    route::Route,
    state::{FromGoogle, use_app},
    ui::{Buzz, Glyph, GoogleMark, Icon, WayOut, Wordmark},
};

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Checking,
    /// They came with Google and pick a username.
    Joining,
    SignIn,
}

#[component]
pub fn Auth() -> impl IntoView {
    let app = use_app();
    // Somebody Google knows and we do not.
    let newcomer = RwSignal::new(None::<Newcomer>);
    // They say that they have an account after all, so Google gets connected to the one they sign in to.
    let connecting = RwSignal::new(false);
    let joining = app.from_google.get_untracked() == Some(FromGoogle::Joining);
    let checking = RwSignal::new(joining);
    if joining {
        app.from_google.set(None);
        spawn_local(async move {
            match api::get("/auth/google/newcomer").await {
                Ok(found) => newcomer.set(Some(found)),
                Err(error) => {
                    dom::forget_query("google");
                    app.complain(&error);
                }
            }
            checking.set(false);
        });
    }
    let step = Memo::new(move |_| match newcomer.with(Option::is_some) {
        _ if checking.get() => Step::Checking,
        true if !connecting.get() => Step::Joining,
        _ => Step::SignIn,
    });
    // Google has to be shown once more.
    let start_over = move || {
        dom::forget_query("google");
        newcomer.set(None);
        connecting.set(false);
    };
    view! {
        <main class="auth">
            <WayOut/>
            <div class="auth-mark"><Wordmark opening=true/></div>
            {move || match step.get() {
                Step::Checking => view! { <div class="auth-form"><Buzz/></div> }.into_any(),
                Step::Joining => newcomer
                    .get_untracked()
                    .map(|who| view! { <Joining who connecting on_expired=move |()| start_over()/> })
                    .into_any(),
                Step::SignIn => view! { <SignIn connecting on_expired=move |()| start_over()/> }.into_any(),
            }}
            <LanguagePicker/>
        </main>
    }
}

/// Where a trip to Google starts. It ends at `to`, with what `aim` stands for.
pub fn google_page(aim: &str, to: &str) -> String {
    format!("/api/auth/google?aim={aim}&to={}&lang={}", api::encode(to), lang::current().code())
}

/// Follows what Google asks for: their mark, their words, and a button that is easy to find.
#[component]
fn GoogleButton() -> impl IntoView {
    // Back to where they were, such as an invitation.
    let location = window().location();
    let here = format!("{}{}", location.pathname().unwrap_or_default(), location.search().unwrap_or_default());
    view! {
        <a class="btn google" href=google_page("enter", &here)><GoogleMark/>{t!("Continue with Google")}</a>
    }
}

/// The last step for people who came with Google.
#[component]
fn Joining(who: Newcomer, connecting: RwSignal<bool>, #[prop(into)] on_expired: Callback<()>) -> impl IntoView {
    let app = use_app();
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<(&'static str, String)>);
    let name = RwSignal::new(who.name);
    let username = RwSignal::new(who.username);
    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let request = Join {
            username: username.get_untracked().trim().to_lowercase(),
            display_name: name.get_untracked().trim().to_owned(),
        };
        problem.set(check_names(&request.display_name, &request.username));
        if let Some((field, _)) = problem.get_untracked() {
            return dom::focus(field);
        }
        busy.set(true);
        spawn_local(async move {
            let joined = api::post::<Me>("/auth/google/newcomer", &request).await;
            busy.set(false);
            match joined {
                Ok(me) => app.enter(me),
                Err(error) if error.code == "show_google" => {
                    app.complain(&error);
                    on_expired.try_run(());
                }
                Err(error) => {
                    let field = if error.code == "username_taken" { "username" } else { "form" };
                    problem.set(Some((field, error.message)));
                    dom::focus(field);
                }
            }
        });
    };
    let error_of = move |field: &'static str| {
        move || problem.with(|p| p.as_ref().filter(|(f, _)| *f == field).map(|(_, m)| m.clone()))
    };
    dom::after_paint(|| dom::focus("username"));
    view! {
        <form class="auth-form" novalidate on:submit=submit>
            <h1>{t!("One last thing")}</h1>
            <p>{if who.email.is_empty() {
                t!("Pick the name under which friends find you.").to_owned()
            } else {
                t!("You came as {email}. Pick the name under which friends find you.", email = who.email)
            }}</p>
            <Field id="name" label=t!("Name") error=Signal::derive(error_of("name"))>
                <input id="name" name="name" autocomplete="name" maxlength=limits::DISPLAY_NAME_MAX
                    aria-describedby="name-note" aria-invalid=move || error_of("name")().is_some().to_string()
                    prop:value=name on:input=move |e| name.set(event_target_value(&e))/>
            </Field>
            <Field id="username" label=t!("Username") error=Signal::derive(error_of("username"))
                note=Signal::derive(|| t!("Lowercase letters, numbers and underscores. Friends find you by this name."))>
                <input id="username" name="username" autocomplete="username" autocapitalize="none" spellcheck="false"
                    maxlength=limits::USERNAME_MAX aria-describedby="username-note"
                    aria-invalid=move || error_of("username")().is_some().to_string()
                    prop:value=username on:input=move |e| username.set(event_target_value(&e))/>
            </Field>
            <p class="field-error" id="form" tabindex="-1" role="alert">{error_of("form")}</p>
            <button type="submit" class="btn primary" disabled=busy>
                {move || if busy.get() { t!("Checking…") } else { t!("Create account") }}
            </button>
            <p class="auth-switch">
                {t!("Already have an account here?")}
                " "
                <button type="button" class="link" on:click=move |_| connecting.set(true)>{t!("Connect it to Google")}</button>
            </p>
        </form>
    }
}

#[component]
fn SignIn(connecting: RwSignal<bool>, #[prop(into)] on_expired: Callback<()>) -> impl IntoView {
    let app = use_app();
    let options = RwSignal::new(SignInOptions { signup: true, google: false });
    spawn_local(async move {
        if let Ok(found) = api::get("/auth/options").await {
            options.set(found);
        }
    });
    let joining = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<(String, String)>);
    let name = RwSignal::new(String::new());
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    // Suggests a username from the name, until people change it themselves.
    let suggested = RwSignal::new(true);
    let invited = move || app.route.with(|r| matches!(r, Route::Invite(_)));

    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let (user, pass) = (username.get_untracked().trim().to_lowercase(), password.get_untracked());
        let wrong = if joining.get_untracked() {
            check(&name.get_untracked(), &user, &pass)
        } else if user.is_empty() {
            Some(("username", t!("Enter your username").to_owned()))
        } else if pass.is_empty() {
            Some(("password", t!("Enter your password").to_owned()))
        } else {
            None
        };
        if let Some((field, message)) = wrong {
            problem.set(Some((field.to_owned(), message)));
            dom::focus(field);
            return;
        }
        problem.set(None);
        busy.set(true);
        let display_name = name.get_untracked().trim().to_owned();
        let connect_google = connecting.get_untracked();
        spawn_local(async move {
            let result: api::Reply<Me> = if joining.get_untracked() {
                api::post("/auth/register", &Register { username: user, display_name, password: pass }).await
            } else {
                api::post("/auth/login", &Login { username: user, password: pass, connect_google }).await
            };
            busy.set(false);
            match result {
                Ok(me) => {
                    app.enter(me);
                    if connect_google {
                        app.say(t!("Connected. From now on you can sign in with Google"));
                    }
                }
                Err(error) => {
                    let field = match error.code.as_str() {
                        "username_taken" => "username",
                        "bad_credentials" => "password",
                        // Without Google they get in all the same, with what they have typed.
                        "show_google" | "google_connected" | "google_taken" => {
                            on_expired.try_run(());
                            "form"
                        }
                        _ => "form",
                    };
                    problem.set(Some((field.to_owned(), error.message)));
                    dom::focus(field);
                }
            }
        });
    };
    let error_of = move |field: &'static str| {
        move || problem.with(|p| p.as_ref().filter(|(f, _)| f == field).map(|(_, m)| m.clone()))
    };
    let switch = move |_| {
        problem.set(None);
        if connecting.get_untracked() {
            // Google has told us almost everything a new account takes.
            return connecting.set(false);
        }
        joining.update(|j| *j = !*j);
    };

    view! {
        <form class="auth-form" novalidate on:submit=submit>
            <h1>{move || if joining.get() { t!("Create your account") } else { t!("Sign in to Hubbub") }}</h1>
            <p>
                {move || if connecting.get() {
                    t!("Sign in with your password this one time. After that, Google is all it takes.")
                } else if invited() {
                    t!("You were invited to a chat. Sign in to see the invitation.")
                } else {
                    t!("Chat with everyone, and bring your own AI and plugins.")
                }}
            </p>
            <Show when=move || !connecting.get() && options.with(|o| o.google)>
                <GoogleButton/>
                <p class="auth-or">{t!("or")}</p>
            </Show>
            <Show when=move || joining.get()>
                <Field id="name" label=t!("Name") error=Signal::derive(error_of("name"))>
                    <input id="name" name="name" autocomplete="name" maxlength=limits::DISPLAY_NAME_MAX
                        aria-describedby="name-note" aria-invalid=move || error_of("name")().is_some().to_string()
                        prop:value=name on:input=move |e| {
                            let text = event_target_value(&e);
                            if suggested.get_untracked() {
                                username.set(suggest_username(&text));
                            }
                            name.set(text);
                        }/>
                </Field>
            </Show>
            <Field id="username" label=t!("Username") error=Signal::derive(error_of("username"))
                note=Signal::derive(move || {
                    if joining.get() {
                        t!("Lowercase letters, numbers and underscores. Friends find you by this name.")
                    } else {
                        ""
                    }
                })>
                <input id="username" name="username" autocomplete="username" autocapitalize="none" spellcheck="false"
                    maxlength=limits::USERNAME_MAX aria-describedby="username-note"
                    aria-invalid=move || error_of("username")().is_some().to_string()
                    prop:value=username on:input=move |e| {
                        suggested.set(false);
                        username.set(event_target_value(&e));
                    }/>
            </Field>
            <Field id="password" label=t!("Password") error=Signal::derive(error_of("password"))
                note=Signal::derive(move || if joining.get() { t!("At least 8 characters.") } else { "" })>
                <input id="password" name="password" type="password" maxlength=limits::PASSWORD_MAX
                    autocomplete=move || if joining.get() { "new-password" } else { "current-password" }
                    aria-describedby="password-note"
                    aria-invalid=move || error_of("password")().is_some().to_string()
                    prop:value=password on:input=move |e| password.set(event_target_value(&e))/>
            </Field>
            <p class="field-error" id="form" tabindex="-1" role="alert">{error_of("form")}</p>
            <button type="submit" class="btn primary" disabled=busy>
                {move || match (busy.get(), joining.get()) {
                    (true, _) => t!("Checking…"),
                    (_, true) => t!("Create account"),
                    _ => t!("Sign in"),
                }}
            </button>
            <Show when=move || options.with(|o| o.signup)>
                <p class="auth-switch">
                    {move || if joining.get() { t!("Already have an account?") } else { t!("New to Hubbub?") }}
                    " "
                    <button type="button" class="link" on:click=switch>
                        {move || if joining.get() { t!("Sign in") } else { t!("Create account") }}
                    </button>
                </p>
            </Show>
        </form>
    }
}

/// Small and always in the same corner, for people who cannot read the rest of the page.
#[component]
fn LanguagePicker() -> impl IntoView {
    view! {
        <label class="auth-lang">
            <Glyph icon=Icon::Globe/>
            <span class="visually-hidden">{t!("Language")}</span>
            <select on:change=move |e| {
                if let Some(lang) = Lang::from_code(&event_target_value(&e)) {
                    change_lang(lang);
                }
            }>
                {Lang::ALL
                    .into_iter()
                    .map(|lang| view! {
                        <option value=lang.code() lang=lang.code() selected=lang == lang::current()>{lang.name()}</option>
                    })
                    .collect_view()}
            </select>
        </label>
    }
}

/// A label, a field, and a line that is always kept free for a note or an error.
#[component]
fn Field(
    id: &'static str,
    label: &'static str,
    error: Signal<Option<String>>,
    #[prop(optional)] note: Signal<&'static str>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="field" class:wrong=move || error.get().is_some()>
            <label for=id>{label}</label>
            {children()}
            <small id=format!("{id}-note")>{move || error.get().unwrap_or_else(|| note.get().to_owned())}</small>
        </div>
    }
}

fn check(name: &str, username: &str, password: &str) -> Option<(&'static str, String)> {
    let too_short = password.chars().count() < limits::PASSWORD_MIN;
    check_names(name, username).or_else(|| {
        too_short
            .then(|| ("password", t!("The password needs at least {min} characters", min = limits::PASSWORD_MIN)))
    })
}

fn check_names(name: &str, username: &str) -> Option<(&'static str, String)> {
    if name.trim().is_empty() {
        return Some(("name", t!("Tell people your name").to_owned()));
    }
    if !valid_username(username) {
        return Some((
            "username",
            t!(
                "Usernames have {min} to {max} characters: lowercase letters, digits and _, starting with a letter",
                min = limits::USERNAME_MIN,
                max = limits::USERNAME_MAX
            ),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_at_the_field_to_fix() {
        assert_eq!(check("", "ann", "correct horse").unwrap().0, "name");
        assert_eq!(check("Ann", "Ann!", "correct horse").unwrap().0, "username");
        assert_eq!(check("Ann", "ann_01", "short").unwrap().0, "password");
        assert!(check("Ann", "ann_01", "correct horse").is_none());
    }
}
