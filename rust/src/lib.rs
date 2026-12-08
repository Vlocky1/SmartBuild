mod predictor;
pub use predictor::*;

use jni::objects::{JClass, JIntArray};
use jni::sys::{jboolean, jint, jintArray};
use jni::JNIEnv;

fn read(env: &JNIEnv, arr: &JIntArray) -> Option<Vec<i32>> {
    let len = env.get_array_length(arr).ok()? as usize;
    let mut buf = vec![0i32; len];
    env.get_int_array_region(arr, 0, &mut buf).ok()?;
    Some(buf)
}

/// Retourne [période, confiance en %, cellules...] ou null si rien à prolonger.
#[no_mangle]
pub extern "system" fn Java_com_smartbuild_SmartBuild_predict<'l>(
    env: JNIEnv<'l>,
    _class: JClass<'l>,
    context: JIntArray<'l>,
    target: JIntArray<'l>,
    u: jint,
    v: jint,
    depth: jint,
    length: jint,
    overwrite: jboolean,
) -> jintArray {
    // Un panic Rust ne doit jamais faire planter le jeu.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Option<jintArray> {
        let ctx = read(&env, &context)?;
        let tgt = read(&env, &target)?;
        let params = Params {
            u: usize::try_from(u).ok()?,
            v: usize::try_from(v).ok()?,
            depth: usize::try_from(depth).ok()?,
            length: usize::try_from(length).ok()?,
            overwrite: overwrite != 0,
        };
        let pred = predict(&ctx, &tgt, &params)?;

        let mut out: Vec<jint> = Vec::with_capacity(pred.cells.len() + 2);
        out.push(pred.period as jint);
        out.push((pred.confidence * 100.0).round() as jint);
        out.extend_from_slice(&pred.cells);

        let arr = env.new_int_array(out.len() as jint).ok()?;
        env.set_int_array_region(&arr, 0, &out).ok()?;
        Some(arr.into_raw())
    }));
    result.ok().flatten().unwrap_or(std::ptr::null_mut())
}
