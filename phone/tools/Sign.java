import com.android.apksig.ApkSigner;
import com.android.apksig.ApkVerifier;
import java.io.File;
import java.io.FileInputStream;
import java.nio.file.Files;
import java.security.KeyStore;
import java.security.PrivateKey;
import java.security.cert.X509Certificate;
import java.util.List;

/** Signs an apk with the key in a .p12, then checks the result the way Android 8 and later do. Usage: Sign in.apk out.apk key.p12 password-file */
public class Sign {
  public static void main(String[] a) throws Exception {
    char[] pass = Files.readString(new File(a[3]).toPath()).trim().toCharArray();
    KeyStore keys = KeyStore.getInstance("PKCS12");
    try (FileInputStream in = new FileInputStream(a[2])) { keys.load(in, pass); }
    X509Certificate cert = (X509Certificate) keys.getCertificate("app");
    new ApkSigner.Builder(List.of(new ApkSigner.SignerConfig.Builder("app", (PrivateKey) keys.getKey("app", pass), List.of(cert)).build()))
        .setInputApk(new File(a[0])).setOutputApk(new File(a[1])).setMinSdkVersion(26).setV1SigningEnabled(false).setV2SigningEnabled(true).setV3SigningEnabled(true).setV4SigningEnabled(false)
        .build().sign();
    ApkVerifier.Result r = new ApkVerifier.Builder(new File(a[1])).setMinCheckedPlatformVersion(26).build().verify();
    r.getErrors().forEach(e -> System.err.println(e));
    r.getWarnings().forEach(e -> System.err.println(e));
    if (!r.isVerified() || !r.isVerifiedUsingV2Scheme() || !r.isVerifiedUsingV3Scheme()) throw new Exception("the signature doesn't verify");
    byte[] sha = java.security.MessageDigest.getInstance("SHA-256").digest(r.getSignerCertificates().get(0).getEncoded());
    System.out.println("signed and verified (v2, v3), certificate " + java.util.HexFormat.of().formatHex(sha));
  }
}
