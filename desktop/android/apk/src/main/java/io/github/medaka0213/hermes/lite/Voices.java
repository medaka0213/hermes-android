package io.github.medaka0213.hermes.lite;

import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaPlayer;
import android.media.MediaRecorder;
import android.os.Build;

import java.io.File;
import java.io.IOException;
import java.nio.file.Files;

/**
 * Records what is said for voice input, and plays a reply read aloud. Everything here runs on the
 * UI thread. Both go through a file in the app's cache, which is deleted as soon as it was used.
 */
final class Voices {
    /** The kinds of {@link HermesActivity#onVoice}. */
    static final int STARTED = 0;
    static final int RECORDED = 1;
    static final int PLAYED = 2;
    static final int FAILED = 3;

    private static final String PREFIX = "hermes-voice-";
    /** What speech is recorded at: enough for any recogniser, and small. */
    private static final int RATE = 16_000;
    private static final int BITS_PER_SECOND = 64_000;

    private final HermesActivity activity;
    private boolean swept;

    private MediaRecorder recorder;
    private long recording;
    private File recorded;

    private MediaPlayer player;
    private long playing;
    private File played;
    private AudioFocusRequest focus;

    Voices(HermesActivity activity) {
        this.activity = activity;
    }

    void record(long id) {
        cancel();
        recording = id;
        try {
            recorded = file();
            recorder = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ? new MediaRecorder(activity) : new MediaRecorder();
            recorder.setAudioSource(MediaRecorder.AudioSource.VOICE_RECOGNITION);
            recorder.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4);
            recorder.setAudioEncoder(MediaRecorder.AudioEncoder.AAC);
            recorder.setAudioChannels(1);
            recorder.setAudioSamplingRate(RATE);
            recorder.setAudioEncodingBitRate(BITS_PER_SECOND);
            recorder.setOutputFile(recorded);
            recorder.prepare();
            recorder.start();
        } catch (IOException | RuntimeException unavailable) {
            cancel();
            HermesActivity.onVoice(FAILED, id, "録音を始められませんでした。ほかのアプリがマイクを使っていないか確認してください", null);
            return;
        }
        HermesActivity.onVoice(STARTED, id, "", null);
    }

    /** Ends the recording, if there is one, and hands it over. */
    void finish() {
        if (recorder == null) {
            return;
        }
        long id = recording;
        byte[] sound = null;
        try {
            recorder.stop();
            sound = Files.readAllBytes(recorded.toPath());
        } catch (IOException | RuntimeException nothingRecorded) {
            // It was stopped before the first sound came.
        }
        cancel();
        if (sound == null || sound.length == 0) {
            HermesActivity.onVoice(FAILED, id, "録音できませんでした。もう少し長く話してください", null);
        } else {
            HermesActivity.onVoice(RECORDED, id, "audio/mp4", sound);
        }
    }

    /** Ends the recording and drops it. */
    void cancel() {
        if (recorder != null) {
            recorder.release();
            recorder = null;
        }
        recorded = delete(recorded);
    }

    void play(long id, String mime, byte[] sound) {
        silence();
        playing = id;
        try {
            played = file();
            Files.write(played.toPath(), sound);
            AudioAttributes speech = new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build();
            player = new MediaPlayer();
            player.setAudioAttributes(speech);
            player.setDataSource(played.getPath());
            player.setOnCompletionListener(done -> ended(id, PLAYED, ""));
            player.setOnErrorListener((broken, what, extra) -> {
                ended(id, FAILED, "音声を再生できませんでした（" + mime + "）");
                return true;
            });
            player.setOnPreparedListener(MediaPlayer::start);
            // A call, or another app's sound, ends it.
            focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                    .setAudioAttributes(speech)
                    .setOnAudioFocusChangeListener(change -> {
                        if (change == AudioManager.AUDIOFOCUS_LOSS || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
                            ended(id, PLAYED, "");
                        }
                    })
                    .build();
            int granted = activity.getSystemService(AudioManager.class).requestAudioFocus(focus);
            if (granted != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                ended(id, FAILED, "いまは再生できません（通話中など、ほかの音声が優先されています）");
                return;
            }
            player.prepareAsync();
        } catch (IOException | RuntimeException broken) {
            ended(id, FAILED, "音声を再生できませんでした（" + mime + "）");
        }
    }

    private void ended(long id, int kind, String text) {
        // One stopped since still says so sometimes.
        if (playing != id) {
            return;
        }
        silence();
        HermesActivity.onVoice(kind, id, text, null);
    }

    /** Ends what is played, without a word. */
    void silence() {
        playing = 0;
        if (player != null) {
            player.release();
            player = null;
        }
        if (focus != null) {
            activity.getSystemService(AudioManager.class).abandonAudioFocusRequest(focus);
            focus = null;
        }
        played = delete(played);
    }

    /** A new file, once those a process that ended left behind are gone. */
    private File file() throws IOException {
        File cache = activity.getCacheDir();
        if (!swept) {
            swept = true;
            File[] left = cache.listFiles((dir, name) -> name.startsWith(PREFIX));
            for (File old : left == null ? new File[0] : left) {
                delete(old);
            }
        }
        return File.createTempFile(PREFIX, null, cache);
    }

    private static File delete(File file) {
        if (file != null) {
            // Left behind, it goes with the next sweep.
            boolean ignored = file.delete();
        }
        return null;
    }
}
