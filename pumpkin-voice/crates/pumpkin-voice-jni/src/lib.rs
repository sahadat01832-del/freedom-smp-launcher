//! JNI bindings for `org.pumpkinvoice.app.NativeVoiceEngine`.
//! Zero external crates, compiled as `libpumpkin_voice.so` for arm64-v8a and armeabi-v7a.

mod engine;
mod jni_abi;

use engine::VoiceEngine;
use jni_abi::*;

#[inline]
unsafe fn handle_ref<'a>(handle: JLong) -> Option<&'a VoiceEngine> {
    if handle == 0 {
        None
    } else {
        Some(&*(handle as *const VoiceEngine))
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeCreate(
    _env: JNIEnv,
    _cls: JClass,
) -> JLong {
    let eng = Box::new(VoiceEngine::new());
    Box::into_raw(eng) as JLong
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeDestroy(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
) {
    if handle != 0 {
        let _ = Box::from_raw(handle as *mut VoiceEngine);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativePair(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    host: JString,
    port: JInt,
    username: JString,
    code: JString,
) -> JString {
    let Some(eng) = handle_ref(handle) else {
        return string_to_jstring(env, "ERR:Invalid engine");
    };
    let h = jstring_to_string(env, host);
    let u = jstring_to_string(env, username);
    let c = jstring_to_string(env, code);
    match eng.pair(&h, port as u16, &u, &c) {
        Ok(()) => string_to_jstring(env, "OK"),
        Err(e) => string_to_jstring(env, &format!("ERR:{e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeConnectToken(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    host: JString,
    port: JInt,
    username: JString,
    token_hex: JString,
) -> JString {
    let Some(eng) = handle_ref(handle) else {
        return string_to_jstring(env, "ERR:Invalid engine");
    };
    let h = jstring_to_string(env, host);
    let u = jstring_to_string(env, username);
    let t = jstring_to_string(env, token_hex);
    match eng.connect_token(&h, port as u16, &u, &t) {
        Ok(()) => string_to_jstring(env, "OK"),
        Err(e) => string_to_jstring(env, &format!("ERR:{e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeDisconnect(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.disconnect();
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSetRange(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    range: JInt,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.set_range(range.clamp(0, 2) as u8);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSetNoiseGate(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    threshold: JFloat,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.set_noise_gate(threshold);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSetNoiseCancel(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    enabled: JBoolean,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.set_noise_suppression(enabled != 0);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSetAggressiveNr(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    aggressive: JBoolean,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.set_aggressive_nr(aggressive != 0);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSetOpusEnabled(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    enabled: JBoolean,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.set_opus_enabled(enabled != 0);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSetDeafen(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    deafened: JBoolean,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.set_deafen(deafened != 0);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSetMegaphone(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    enabled: JBoolean,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.set_megaphone(enabled != 0);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSetTeam(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    mode: JInt,
    team_name: JString,
) {
    if let Some(eng) = handle_ref(handle) {
        let name = jstring_to_string(env, team_name);
        eng.set_team(mode.clamp(0, 2) as u8, &name);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeTeamManage(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    action: JInt,
    target: JString,
) {
    if let Some(eng) = handle_ref(handle) {
        let tgt = jstring_to_string(env, target);
        eng.team_manage(action.clamp(1, 6) as u8, &tgt);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSendTeamInvite(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    target: JString,
    team_name: JString,
) {
    if let Some(eng) = handle_ref(handle) {
        let t = jstring_to_string(env, target);
        let tm = jstring_to_string(env, team_name);
        eng.send_team_invite(&t, &tm);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeRespondTeamInvite(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    accept: JBoolean,
    from: JString,
    team_name: JString,
) {
    if let Some(eng) = handle_ref(handle) {
        let f = jstring_to_string(env, from);
        let tm = jstring_to_string(env, team_name);
        eng.respond_team_invite(accept != 0, &f, &tm);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeAdminCmd(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    action: JInt,
    target: JString,
) {
    if let Some(eng) = handle_ref(handle) {
        let t = jstring_to_string(env, target);
        eng.admin_cmd(action as u8, &t);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSetPlayerAudio(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    player: JString,
    vol: JFloat,
    muted: JBoolean,
) {
    if let Some(eng) = handle_ref(handle) {
        let p = jstring_to_string(env, player);
        eng.set_player_audio(&p, vol, muted != 0);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativePushMicPcm(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    pcm_arr: JShortArray,
    transmit_enabled: JBoolean,
    bypass_gate: JBoolean,
) -> JInt {
    let Some(eng) = handle_ref(handle) else {
        return 0;
    };
    let mut pcm = Vec::with_capacity(320);
    read_short_array(env, pcm_arr, &mut pcm);
    eng.push_mic_pcm(&mut pcm, transmit_enabled != 0, bypass_gate != 0)
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeMixStereoPcm(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    stereo_arr: JShortArray,
) -> JInt {
    let Some(eng) = handle_ref(handle) else {
        return 0;
    };
    let mut buf = vec![0i16; 640];
    let active = eng.mix_stereo_pcm(&mut buf);
    write_short_array(env, stereo_arr, &buf);
    active
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeRequestShopSync(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    page: JInt,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.request_shop_sync_page(page.clamp(0, 15) as u8);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeBuyShopItem(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    item_id: JInt,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.buy_shop_item(item_id.clamp(0, 65535) as u16);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativeSellShopItem(
    _env: JNIEnv,
    _cls: JClass,
    handle: JLong,
    item_id: JInt,
) {
    if let Some(eng) = handle_ref(handle) {
        eng.sell_shop_item(item_id.clamp(0, 65535) as u16);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_pumpkinvoice_app_NativeVoiceEngine_nativePollState(
    env: JNIEnv,
    _cls: JClass,
    handle: JLong,
) -> JString {
    let Some(eng) = handle_ref(handle) else {
        return string_to_jstring(env, "STATUS|0|0|0|0|0||\n");
    };
    let snap = eng.poll_state();
    string_to_jstring(env, &snap)
}
