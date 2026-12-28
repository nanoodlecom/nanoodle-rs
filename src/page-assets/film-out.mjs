// How the page of a film talks to the executor, which writes the film with ffmpeg: README.md describes the addresses.
export const send = async (path, body, more) => {
  const answer = await fetch(path, { method: "POST", body, ...more });
  if (!answer.ok) throw new Error(`the executor answered ${path} with ${answer.status}`);
  return answer;
};

/**
 * Send picture number `picture`, counted from 0, as raw RGBA. On a busy computer Chromium now and then drops a request before its body
 * is out, so that one is sent again.
 */
export async function hand({ width, height, fps }, picture, pixels) {
  // As a Blob, because Playwright takes a copy of any other body.
  const path = `film?width=${width}&height=${height}&fps=${fps}&picture=${picture}`, body = new Blob([pixels]);
  try { return await send(path, body); }
  catch (e) {
    if (!(e instanceof TypeError)) throw e; // the executor has answered
    return send(path, body);
  }
}

let told = -Infinity, percent = 0;
/** The executor gives up after two quiet minutes. This tells it that work goes on: at most once a second, and at every tenth of the film. */
export function alive(done) {
  const more = done >= percent + 10;
  if (!more && performance.now() < told + 1000) return;
  told = performance.now();
  if (more) percent = done;
  send(more ? `alive?percent=${percent}` : "alive").catch(() => {});
}
