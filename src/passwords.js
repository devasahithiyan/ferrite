// Watches sign-in forms. Runs in a world of its own, so the page can't see any
// of this, or send messages as if it were this script.
{
  const send = (...message) => webkit.messageHandlers.passwords.postMessage(message);
  const hint = e => (e.autocomplete || "").toLowerCase();
  const visible = e => e.isConnected && e.getClientRects().length > 0 && getComputedStyle(e).visibility !== "hidden";
  const seen = new WeakSet();
  // Stays true after a "show password" button turns the field into plain text.
  const secret = e => {
    if (e.type === "password" && !/cc-|one-time/.test(hint(e))) seen.add(e);
    return seen.has(e);
  };
  // In page order, including those inside web components.
  const inputs = root => [...root.querySelectorAll("*")].flatMap(e =>
    e instanceof HTMLInputElement ? [e] : e.shadowRoot ? inputs(e.shadowRoot) : []);
  // What was really clicked or typed in, even inside a web component.
  const origin = event => event.composedPath()[0];
  const secrets = (root = document) => inputs(root).filter(e => secret(e) && visible(e));
  const named = e => /username|email/.test(hint(e)) || e.type === "email";
  const texty = e => ["text", "email", "tel"].includes(e.type) && !seen.has(e);
  const home = e => e.form || document;

  /// The username field that goes with a password field.
  const userField = (root, password) => {
    const all = inputs(root);
    const before = (password ? all.slice(0, all.indexOf(password)) : all).filter(texty);
    return before.filter(named).pop() || before.filter(visible).pop();
  };

  // Some sites ask for the name first, and the password on the next screen.
  // Nothing below searches the page until a password has been typed.
  let lastUser = "", watching = 0, typed = false;
  addEventListener("input", event => {
    const e = origin(event);
    if (!(e instanceof HTMLInputElement)) return;
    if (secret(e)) typed = true;
    else if (texty(e) && named(e)) lastUser = e.value;
  }, true);

  const submitted = root => {
    if (!typed) return;
    const filled = secrets(root).filter(e => e.value);
    if (!filled.length) return;
    // With more than one, the last is the new password.
    const password = filled[filled.length - 1];
    send("login", userField(root, filled[0])?.value || lastUser, password.value);
    clearInterval(watching);
    let turns = 0;
    watching = setInterval(() => {
      if (!secrets().length) send("gone");
      if (!secrets().length || ++turns > 30) clearInterval(watching);
    }, 500);
  };
  addEventListener("submit", e => submitted(e.target), true);
  addEventListener("click", e => {
    const button = e.composedPath().find(n => n.matches?.("button,[type=submit],[role=button]"));
    if (button) submitted(button.form || document);
  }, true);
  addEventListener("keydown", e => {
    if (e.key === "Enter" && origin(e) instanceof HTMLInputElement) submitted(home(origin(e)));
  }, true);

  // A page without a password field means the last sign-in worked.
  globalThis.lookForForm = () => { if (!secrets().length) send("gone"); };

  let field;
  addEventListener("focusin", event => {
    const e = origin(event);
    if (!(e instanceof HTMLInputElement) || e.value) return;
    const signIn = secret(e) ? hint(e) !== "new-password"
      : texty(e) && (/username/.test(hint(e)) || userField(home(e), secrets(home(e))[0]) === e && secrets(home(e)).length);
    if (signIn) { field = e; send("focus"); }
  }, true);

  // Pages that keep their own copy of a field notice the events, not the value.
  const type = (e, text) => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(e, text);
    for (const name of ["input", "change"]) e.dispatchEvent(new Event(name, { bubbles: true }));
  };
  globalThis.fillSignIn = (user, password) => {
    if (!field?.isConnected) return false;
    const root = home(field);
    const box = secrets(root).find(e => hint(e) !== "new-password");
    const name = secret(field) ? userField(root, field) : field;
    if (name && visible(name) && !name.readOnly && user) type(name, user);
    if (box) type(box, password);
    lastUser = user;
    return true;
  };
}
