# Keep JNI methods invoked between Kotlin MainActivity and libogw_android.so
-keep class dev.openguyzware.android.MainActivity {
    native <methods>;
    public void openLibraryPickerFromNative();
    public void startPmfMovieFromNative(java.lang.String, java.lang.String, int, int, float);
    public void stopPmfMovieFromNative();
}
-keep class com.google.androidgamesdk.GameActivity { *; }
