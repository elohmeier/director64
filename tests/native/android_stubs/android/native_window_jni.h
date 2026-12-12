#ifndef DIRECTOR64_STUB_NATIVE_WINDOW_JNI_H
#define DIRECTOR64_STUB_NATIVE_WINDOW_JNI_H
#include <jni.h>
#include <android/native_window.h>
ANativeWindow *ANativeWindow_fromSurface(JNIEnv *,jobject);
#endif
