// Makes the editor's animations and transitions for the executors. motion/card.mjs checks the step and paints every
// picture, as in the editor. Here the pictures go to the executor, which writes the film with ffmpeg, so Chromium needs no video encoder.
import { animate } from "./motion/card.mjs";
import { alive, hand } from "./film-out.mjs";

// Without a graphics chip Chromium paints a canvas as if there was one, and that takes seconds for each picture of some scenes. A canvas
// that is going to be read often is painted by the processor at once: 10 to 100 times as fast, and with the same pixels as in a browser
// that has no graphics chip to use.
const { getContext } = OffscreenCanvas.prototype;
OffscreenCanvas.prototype.getContext = function (kind, options) { return getContext.call(this, kind, { ...options, willReadFrequently: true }); };

const readPicture = (src) => new Promise((resolve, reject) => {
  const image = new Image();
  image.onload = () => resolve(image);
  image.onerror = () => reject(new Error("Couldn’t read one of the pictures."));
  image.src = src;
});

/** Paint one picture after the other on the canvas that the editor's encoder reads. Two of them are held at most. */
async function animateFrames(size, draw) {
  const { width, height, seconds, fps } = size, count = Math.round(seconds * fps);
  const pen = new OffscreenCanvas(width, height).getContext("2d", { alpha: false });
  pen.imageSmoothingQuality = "high";
  let sent;
  for (let i = 0; i < count; i++) {
    draw(pen, i / count, i / fps);
    const { data } = pen.getImageData(0, 0, width, height);
    await sent; // ffmpeg writes a picture while the next one is painted
    sent = hand(size, i, data);
    alive(Math.floor(100 * (i + 1) / count));
  }
  await sent;
}

/** The pictures of a film go to the executor on the way, so there is no value. */
export async function makeMotion({ type, fields, image, image2, background }) {
  try {
    await animate({ type, fields }, { image, image2, background }, { media: { animationReady() {}, readPicture, animateFrames } });
  } catch ({ message }) {
    // The executor has checked the settings. Only rendering can check the image and whether the end word is visible.
    throw Object.assign(new Error(message), { code: message.startsWith("The layout") ? "invalid-setting" : "media-failed" });
  }
}
