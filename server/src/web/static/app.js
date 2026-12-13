// Burnout Paradise Online: turns push notifications on and off for this
// browser on the notifications page. The only script on the site.
"use strict";

(() => {
  const panel = document.getElementById("push");
  if (!panel) return;
  const status = document.getElementById("push-status");
  const onButton = document.getElementById("push-on");
  const offButton = document.getElementById("push-off");
  const csrf = panel.dataset.csrf;
  const key = panel.dataset.key;

  const say = (text) => { status.textContent = text; };
  const show = (subscribed) => {
    onButton.hidden = subscribed;
    offButton.hidden = !subscribed;
  };

  const standalone = window.matchMedia("(display-mode: standalone)").matches || navigator.standalone === true;
  if (!("serviceWorker" in navigator) || !("PushManager" in window) || !("Notification" in window)) {
    say(/iPhone|iPad|iPod/.test(navigator.userAgent) && !standalone
      ? "On iPhone and iPad, add this site to your Home Screen first (see below), then open it from there."
      : "This browser cannot receive notifications.");
    return;
  }

  const keyBytes = (base64url) => {
    const base64 = (base64url + "=".repeat((4 - (base64url.length % 4)) % 4)).replace(/-/g, "+").replace(/_/g, "/");
    return Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
  };

  const post = (path, fields) => fetch(path, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams(Object.assign({ csrf }, fields)),
  });

  const ready = navigator.serviceWorker.register("/sw.js", { scope: "/" }).then(() => navigator.serviceWorker.ready);

  const refresh = async () => {
    const registration = await ready;
    const subscription = await registration.pushManager.getSubscription();
    if (Notification.permission === "denied") {
      say("Notifications are blocked for this site in your browser settings.");
      show(false);
      onButton.hidden = true;
      return;
    }
    say(subscription ? "This device gets notifications." : "This device does not get notifications yet.");
    show(Boolean(subscription));
  };

  onButton.addEventListener("click", async () => {
    onButton.disabled = true;
    try {
      const permission = await Notification.requestPermission();
      if (permission !== "granted") {
        say("Permission was not given, so nothing changed.");
        return;
      }
      const registration = await ready;
      const subscription = await registration.pushManager.subscribe({
        userVisibleOnly: true,
        applicationServerKey: keyBytes(key),
      });
      const json = subscription.toJSON();
      const response = await post("/notifications/subscribe", {
        endpoint: json.endpoint,
        p256dh: json.keys.p256dh,
        auth: json.keys.auth,
      });
      if (!response.ok) {
        await subscription.unsubscribe();
        say(response.status === 422 ? "This browser's push service is not supported." : "The server did not save it. Reload and try again.");
        return;
      }
      await refresh();
    } catch (error) {
      say("Could not turn notifications on: " + error.message);
    } finally {
      onButton.disabled = false;
    }
  });

  offButton.addEventListener("click", async () => {
    offButton.disabled = true;
    try {
      const registration = await ready;
      const subscription = await registration.pushManager.getSubscription();
      if (subscription) {
        await post("/notifications/unsubscribe", { endpoint: subscription.endpoint });
        await subscription.unsubscribe();
      }
      await refresh();
    } catch (error) {
      say("Could not turn notifications off: " + error.message);
    } finally {
      offButton.disabled = false;
    }
  });

  refresh().catch((error) => say("Notifications are unavailable: " + error.message));
})();
