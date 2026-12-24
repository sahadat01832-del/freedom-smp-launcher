package org.pumpkinvoice.app;

import android.content.Context;
import android.content.SharedPreferences;

public final class VoicePrefs {
    private static final String PREF_NAME = "pumpkin_voice_prefs";

    // Public Playit endpoints (locked defaults for all players).
    public static final String PUBLIC_VOICE_HOST = "stalling-malaria.tun.ply.gg";
    public static final int PUBLIC_VOICE_PORT = 47740;
    public static final String PUBLIC_MC_HOST = "stalling-consecutive.tun.ply.gg";
    public static final int PUBLIC_MC_PORT = 39543;

    private final SharedPreferences sp;

    public VoicePrefs(Context ctx) {
        this.sp = ctx.getApplicationContext().getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE);
        migrateToPublicV160();
        migrateToPublicV172();
    }

    // v1.7.2: reset only the Bedrock join address to the working public Playit
    // endpoint (stale LAN/dev-override addresses saved by old builds made the
    // PLAY FREEDOM SMP button join the wrong/unreachable server). Token, team,
    // username and all other preferences are preserved untouched.
    private void migrateToPublicV172() {
        if (sp.getBoolean("prefs_migrated_v172", false)) return;
        sp.edit()
                .putString("mc_host", PUBLIC_MC_HOST)
                .putInt("mc_port", PUBLIC_MC_PORT)
                .putBoolean("prefs_migrated_v172", true)
                .apply();
    }

    private void migrateToPublicV160() {
        if (sp.getBoolean("prefs_migrated_v160", false)) return;
        sp.edit()
                .putString("host", PUBLIC_VOICE_HOST)
                .putInt("port", PUBLIC_VOICE_PORT)
                .putString("mc_host", PUBLIC_MC_HOST)
                .putInt("mc_port", PUBLIC_MC_PORT)
                .putBoolean("dev_override", false)
                .putBoolean("mc_prefs_migrated_v155", true)
                .putBoolean("prefs_migrated_v160", true)
                .apply();
    }

    public boolean isDevOverride() { return sp.getBoolean("dev_override", false); }
    public void setDevOverride(boolean v) { sp.edit().putBoolean("dev_override", v).apply(); }

    public void resetToPublicDefaults() {
        sp.edit()
                .putString("host", PUBLIC_VOICE_HOST)
                .putInt("port", PUBLIC_VOICE_PORT)
                .putString("mc_host", PUBLIC_MC_HOST)
                .putInt("mc_port", PUBLIC_MC_PORT)
                .putBoolean("dev_override", false)
                .apply();
    }

    public String getHost() {
        return isDevOverride() ? sp.getString("host", PUBLIC_VOICE_HOST) : PUBLIC_VOICE_HOST;
    }
    public void setHost(String v) { sp.edit().putString("host", v == null ? PUBLIC_VOICE_HOST : v.trim()).apply(); }

    public int getPort() {
        return isDevOverride() ? sp.getInt("port", PUBLIC_VOICE_PORT) : PUBLIC_VOICE_PORT;
    }
    public void setPort(int v) { sp.edit().putInt("port", v).apply(); }

    public String getUsername() { return sp.getString("username", ""); }
    public void setUsername(String v) { sp.edit().putString("username", v.trim()).apply(); }

    public String getTokenHex() { return sp.getString("token_hex", ""); }
    public void setTokenHex(String v) { sp.edit().putString("token_hex", v == null ? "" : v.trim()).apply(); }

    public boolean isPttMode() { return sp.getBoolean("ptt_mode", false); }
    public void setPttMode(boolean v) { sp.edit().putBoolean("ptt_mode", v).apply(); }

    public int getRange() { return sp.getInt("range", 1); } // 0=Whisper, 1=Normal, 2=Shout
    public void setRange(int v) { sp.edit().putInt("range", v).apply(); }

    public float getNoiseGate() { return sp.getFloat("noise_gate", 0.022f); }
    public void setNoiseGate(float v) { sp.edit().putFloat("noise_gate", v).apply(); }

    public String getTeamName() { return sp.getString("team_name", ""); }
    public void setTeamName(String v) { sp.edit().putString("team_name", v.trim()).apply(); }

    public int getTeamMode() { return sp.getInt("team_mode", 0); } // 0=Off, 1=TeamOnly, 2=Hybrid
    public void setTeamMode(int v) { sp.edit().putInt("team_mode", v).apply(); }

    public boolean isPcCompanion() { return sp.getBoolean("pc_companion", false); }
    public void setPcCompanion(boolean v) { sp.edit().putBoolean("pc_companion", v).apply(); }

    public int getFabY() { return sp.getInt("fab_y", 280); }
    public void setFabY(int v) { sp.edit().putInt("fab_y", v).apply(); }

    public boolean isFabRight() { return sp.getBoolean("fab_right", true); }
    public void setFabRight(boolean v) { sp.edit().putBoolean("fab_right", v).apply(); }

    public int getMenuX() { return sp.getInt("menu_x", -1); }
    public void setMenuX(int v) { sp.edit().putInt("menu_x", v).apply(); }

    public int getMenuY() { return sp.getInt("menu_y", -1); }
    public void setMenuY(int v) { sp.edit().putInt("menu_y", v).apply(); }

    public boolean isGameAudioMode() { return sp.getBoolean("game_audio_mode", true); }
    public void setGameAudioMode(boolean v) { sp.edit().putBoolean("game_audio_mode", v).apply(); }

    public String getMcHost() {
        return isDevOverride() ? sp.getString("mc_host", PUBLIC_MC_HOST) : PUBLIC_MC_HOST;
    }
    public void setMcHost(String v) { sp.edit().putString("mc_host", v == null ? PUBLIC_MC_HOST : v.trim()).apply(); }

    public int getMcPort() {
        return isDevOverride() ? sp.getInt("mc_port", PUBLIC_MC_PORT) : PUBLIC_MC_PORT;
    }
    public void setMcPort(int v) { sp.edit().putInt("mc_port", v).apply(); }
}
