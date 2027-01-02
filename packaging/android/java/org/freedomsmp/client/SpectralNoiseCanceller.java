package org.freedomsmp.client;

/**
 * Lightweight real-time spectral noise canceller for 16 kHz mono voice frames.
 * Matches the Rust denoiser: 80 Hz high-pass, 256-point STFT spectral subtraction with
 * spectral-flatness noise tracking, smooth gains, overlap-add and soft limiting.
 * Used by the pure-Java external-server voice path; no Android APIs, so it is testable on a PC.
 */
public final class SpectralNoiseCanceller {
    private static final int FFT_SIZE = 256;
    private static final int HOP = 128;
    private static final int BINS = FFT_SIZE / 2 + 1;

    private final float[] inBuf = new float[FFT_SIZE * 2 + 320];
    private int inLen = 0;
    private final float[] outBuf = new float[FFT_SIZE * 4];
    private int outLen = 0;
    private final float[] ola = new float[HOP];
    private final float[] window = new float[FFT_SIZE];
    private final float[] noisePsd = new float[BINS];
    private final float[] prevGain = new float[BINS];
    private final float[] re = new float[FFT_SIZE];
    private final float[] im = new float[FFT_SIZE];
    private final float[] frame = new float[FFT_SIZE];
    private final float[] pow = new float[BINS];
    private boolean initialized = false;
    private float hpfPrevIn = 0f;
    private float hpfPrevOut = 0f;

    public SpectralNoiseCanceller() {
        reset();
    }

    public void reset() {
        for (int i = 0; i < FFT_SIZE; i++) {
            window[i] = 0.5f - 0.5f * (float) Math.cos(2.0 * Math.PI * i / (FFT_SIZE - 1));
        }
        inLen = FFT_SIZE;
        for (int i = 0; i < inLen; i++) inBuf[i] = 0f;
        outLen = 0;
        for (int i = 0; i < HOP; i++) ola[i] = 0f;
        for (int i = 0; i < BINS; i++) {
            noisePsd[i] = 1e-8f;
            prevGain[i] = 1f;
        }
        initialized = false;
        hpfPrevIn = 0f;
        hpfPrevOut = 0f;
    }

    /** Processes one 16 kHz mono PCM frame in-place. Output length equals input length. */
    public void processFrame(short[] pcm) {
        if (pcm == null || pcm.length == 0) return;
        int n = pcm.length;
        // 1st-order ~80 Hz high-pass removes rumble and mains hum.
        for (int i = 0; i < n; i++) {
            float x = pcm[i] / 32768f;
            float y = 0.9695f * (hpfPrevOut + x - hpfPrevIn);
            hpfPrevIn = x;
            hpfPrevOut = y;
            if (y > 1f) y = 1f;
            if (y < -1f) y = -1f;
            pcm[i] = (short) (y * 32768f);
        }
        if (inLen + n > inBuf.length) {
            // Defensive trim: keep at most one STFT window.
            int keep = Math.min(inLen, FFT_SIZE - 1);
            System.arraycopy(inBuf, inLen - keep, inBuf, 0, keep);
            inLen = keep;
        }
        for (int i = 0; i < n; i++) inBuf[inLen++] = pcm[i] / 32768f;

        while (inLen >= FFT_SIZE) {
            System.arraycopy(inBuf, 0, frame, 0, FFT_SIZE);
            System.arraycopy(inBuf, HOP, inBuf, 0, inLen - HOP);
            inLen -= HOP;
            if (outLen + HOP > outBuf.length) {
                // Never let stale audio build latency.
                int drop = Math.min(outLen, HOP);
                System.arraycopy(outBuf, drop, outBuf, 0, outLen - drop);
                outLen -= drop;
            }
            processBand(frame);
        }

        if (outLen >= n) {
            for (int i = 0; i < n; i++) {
                float v = outBuf[i];
                if (v > 1f) v = 1f;
                if (v < -1f) v = -1f;
                float limited = (float) Math.tanh(v * 1.15f);
                pcm[i] = (short) (limited * 32767f);
            }
            System.arraycopy(outBuf, n, outBuf, 0, outLen - n);
            outLen -= n;
        } else {
            for (int i = 0; i < n; i++) {
                pcm[i] = i < outLen
                        ? (short) (Math.max(-1f, Math.min(1f, outBuf[i])) * 32767f)
                        : 0;
            }
            outLen = 0;
        }
    }

    private void processBand(float[] frame) {
        for (int i = 0; i < FFT_SIZE; i++) {
            re[i] = frame[i] * window[i];
            im[i] = 0f;
        }
        fft(re, im, false);
        for (int k = 0; k < BINS; k++) {
            pow[k] = re[k] * re[k] + im[k] * im[k];
        }
        float logSum = 0f;
        float linSum = 0f;
        for (int k = 2; k < 110; k++) {
            logSum += (float) Math.log(pow[k] + 1e-12f);
            linSum += pow[k];
        }
        float flatness = linSum > 1e-12f
                ? Math.max(0f, Math.min(1f, (float) Math.exp(logSum / 108.0) / (linSum / 108f)))
                : 0f;
        if (!initialized) {
            for (int k = 0; k < BINS; k++) {
                noisePsd[k] = Math.max(1e-9f, pow[k] * 0.03f);
                prevGain[k] = 1f;
            }
            initialized = true;
        }
        float alpha = flatness > 0.30f ? 0.12f : 0.002f;
        for (int k = 0; k < BINS; k++) {
            float target = Math.min(pow[k], noisePsd[k] * 4f + 1e-8f);
            noisePsd[k] = Math.max(1e-9f, (1f - alpha) * noisePsd[k] + alpha * target);
        }
        for (int k = 0; k < BINS; k++) {
            float rawGain;
            if (k == 0) {
                rawGain = 1f;
            } else {
                float p = Math.max(pow[k], 1e-12f);
                float noise = noisePsd[k];
                rawGain = p <= noise * 1.9f
                        ? 0f
                        : (float) Math.sqrt(Math.max(0.0, 1.0 - 1.8 * noise / p));
            }
            float prev = prevGain[k];
            float coeff = rawGain > prev ? 0.55f : 0.25f;
            float smoothed = prev + (rawGain - prev) * coeff;
            prevGain[k] = smoothed;
            float gain = k == 0 ? 1f : Math.max(0.20f, smoothed);
            re[k] *= gain;
            im[k] *= gain;
        }
        for (int k = 1; k < BINS - 1; k++) {
            int m = FFT_SIZE - k;
            re[m] = re[k];
            im[m] = -im[k];
        }
        im[0] = 0f;
        im[BINS - 1] = 0f;
        fft(re, im, true);

        for (int i = 0; i < HOP; i++) {
            if (outLen < outBuf.length) outBuf[outLen++] = ola[i] + re[i];
        }
        for (int i = 0; i < HOP; i++) {
            ola[i] = re[HOP + i];
        }
    }

    private static void fft(float[] re, float[] im, boolean inverse) {
        int j = 0;
        for (int i = 1; i < FFT_SIZE; i++) {
            int bit = FFT_SIZE >> 1;
            while ((j & bit) != 0) {
                j ^= bit;
                bit >>= 1;
            }
            j ^= bit;
            if (i < j) {
                float t = re[i]; re[i] = re[j]; re[j] = t;
                t = im[i]; im[i] = im[j]; im[j] = t;
            }
        }
        for (int len = 2; len <= FFT_SIZE; len <<= 1) {
            double ang = 2.0 * Math.PI / len * (inverse ? 1.0 : -1.0);
            float wlenR = (float) Math.cos(ang);
            float wlenI = (float) Math.sin(ang);
            int half = len >> 1;
            for (int i = 0; i < FFT_SIZE; i += len) {
                float wr = 1f;
                float wi = 0f;
                for (int k = 0; k < half; k++) {
                    float ur = re[i + k];
                    float ui = im[i + k];
                    float vr = re[i + k + half] * wr - im[i + k + half] * wi;
                    float vi = re[i + k + half] * wi + im[i + k + half] * wr;
                    re[i + k] = ur + vr;
                    im[i + k] = ui + vi;
                    re[i + k + half] = ur - vr;
                    im[i + k + half] = ui - vi;
                    float nwr = wr * wlenR - wi * wlenI;
                    wi = wr * wlenI + wi * wlenR;
                    wr = nwr;
                }
            }
        }
        if (inverse) {
            float inv = 1f / FFT_SIZE;
            for (int i = 0; i < FFT_SIZE; i++) {
                re[i] *= inv;
                im[i] *= inv;
            }
        }
    }
}
