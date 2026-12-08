package com.smartbuild;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

public class SmartBuild {
    /**
     * Android refuse de charger un .so depuis le stockage partagé :
     * on le copie d'abord dans un dossier privé de l'application.
     */
    public static void load(String modLibDir, String privateDir) throws IOException {
        String abi = android.os.Process.is64Bit() ? "arm64-v8a" : "armeabi-v7a";
        File src = new File(modLibDir, abi + "/libsmartbuild.so");
        File dst = new File(privateDir, "libsmartbuild.so");
        try (InputStream in = new FileInputStream(src);
             OutputStream out = new FileOutputStream(dst)) {
            byte[] buf = new byte[8192];
            int n;
            while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
        }
        System.load(dst.getAbsolutePath());
    }

    public static native int[] predict(int[] context, int[] target,
                                       int u, int v, int depth, int length,
                                       boolean overwrite);
}
