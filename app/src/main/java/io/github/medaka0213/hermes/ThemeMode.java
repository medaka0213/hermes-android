package io.github.medaka0213.hermes;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.res.Configuration;
import android.view.WindowManager;

/** Manages theme selection across Field Instrument (Light), Olympus Dark, and System default. */
final class ThemeMode {
    static final String PREF_KEY = "theme_mode";
    static final String SYSTEM = "system";
    static final String LIGHT = "light";
    static final String DARK = "dark";

    private ThemeMode() {}

    static String get(Context context) {
        if (context == null) return SYSTEM;
        try {
            String v = context.getSharedPreferences("webapp", Context.MODE_PRIVATE).getString(PREF_KEY, SYSTEM);
            if (LIGHT.equals(v) || DARK.equals(v)) return v;
        } catch (RuntimeException ignored) {}
        return SYSTEM;
    }

    static void set(Context context, String mode) {
        String normalized = LIGHT.equals(mode) ? LIGHT : DARK.equals(mode) ? DARK : SYSTEM;
        context.getSharedPreferences("webapp", Context.MODE_PRIVATE)
                .edit().putString(PREF_KEY, normalized).apply();
    }

    static Context wrap(Context base) {
        if (base == null) return null;
        String mode = get(base);
        if (SYSTEM.equals(mode)) return base;
        return night(base, DARK.equals(mode));
    }

    /** The same context with only day or night changed. */
    static Context night(Context base, boolean dark) {
        Configuration override = new Configuration();
        override.fontScale = 0; // 0 leaves the system's size in place.
        int nightFlag = dark ? Configuration.UI_MODE_NIGHT_YES : Configuration.UI_MODE_NIGHT_NO;
        override.uiMode = (base.getResources().getConfiguration().uiMode & ~Configuration.UI_MODE_NIGHT_MASK) | nightFlag;
        return base.createConfigurationContext(override);
    }

    static AlertDialog showPicker(Activity activity, boolean secure) {
        String current = get(activity);
        String[] values = new String[]{SYSTEM, LIGHT, DARK};
        String[] labels = new String[]{
                (SYSTEM.equals(current) ? "● " : "   ") + activity.getString(R.string.theme_system),
                (LIGHT.equals(current) ? "● " : "   ") + activity.getString(R.string.theme_light),
                (DARK.equals(current) ? "● " : "   ") + activity.getString(R.string.theme_dark)
        };
        AlertDialog dialog = new AlertDialog.Builder(activity)
                .setTitle(R.string.theme_title)
                .setItems(labels, (d, which) -> {
                    String next = values[which];
                    if (!next.equals(current)) {
                        set(activity, next);
                        activity.recreate();
                    }
                })
                .setNegativeButton(android.R.string.cancel, null)
                .create();
        if (secure && dialog.getWindow() != null) {
            dialog.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        }
        dialog.show();
        return dialog;
    }
}
