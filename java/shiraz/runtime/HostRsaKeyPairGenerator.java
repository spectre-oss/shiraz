// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

import android.security.keystore.KeyGenParameterSpec;
import java.security.*;
import java.security.cert.Certificate;
import java.security.spec.AlgorithmParameterSpec;
import java.security.spec.RSAKeyGenParameterSpec;

/** Exportable app-private RSA keys, with ordinary self-signed certificates.
 * No hardware-backed protection, attestation, or Android authorization enforcement. */
public final class HostRsaKeyPairGenerator extends KeyPairGeneratorSpi {
    // sha256WithRSAEncryption (1.2.840.113549.1.1.11) with NULL parameters.
    private static final byte[] SHA256_WITH_RSA_OID =
        new byte[]{6, 9, 42, (byte) 134, 72, (byte) 134, (byte) 247, 13, 1, 1, 11, 5, 0};

    private KeyGenParameterSpec spec;
    private KeyPairGenerator delegate;
    private DarwinRsaKeyPairGenerator darwinDelegate;

    @Override public void initialize(int size, SecureRandom random) {
        throw new InvalidParameterException("KeyGenParameterSpec required");
    }

    @Override public void initialize(AlgorithmParameterSpec parameters, SecureRandom random)
            throws InvalidAlgorithmParameterException {
        spec = null;
        delegate = null;
        darwinDelegate = null;
        KeyGenParameterSpec next = HostKeyStoreProvider.requireSoftwareSpec(parameters);
        AlgorithmParameterSpec algorithm = next.getAlgorithmParameterSpec();
        if (algorithm != null && !(algorithm instanceof RSAKeyGenParameterSpec))
            throw new InvalidAlgorithmParameterException("RSAKeyGenParameterSpec required");
        int size = next.getKeySize();
        RSAKeyGenParameterSpec rsa = (RSAKeyGenParameterSpec) algorithm;
        if (rsa != null && size != -1 && size != rsa.getKeysize())
            throw new InvalidAlgorithmParameterException("Conflicting RSA key sizes");
        if (size == -1) size = rsa == null ? 2048 : rsa.getKeysize();
        if (size < 512 || size > 4096 || size % 8 != 0)
            throw new InvalidAlgorithmParameterException("RSA key size must be 512..4096 bits in multiples of eight");
        if (rsa == null) rsa = new RSAKeyGenParameterSpec(size, RSAKeyGenParameterSpec.F4);
        if (HostOs.darwin()
                && RSAKeyGenParameterSpec.F4.equals(rsa.getPublicExponent())
                && HostTrustProvider.loadNativeIfAvailable()) {
            DarwinRsaKeyPairGenerator nativeGen = new DarwinRsaKeyPairGenerator();
            nativeGen.initialize(rsa, random == null ? new SecureRandom() : random);
            darwinDelegate = nativeGen;
            spec = next;
            return;
        }
        try {
            for (Provider provider : Security.getProviders()) {
                if (provider.getName().equals("AndroidKeyStore")) continue;
                try { delegate = KeyPairGenerator.getInstance("RSA", provider); break; }
                catch (NoSuchAlgorithmException ignored) { }
            }
            if (delegate == null) throw new NoSuchAlgorithmException("No software RSA generator");
            delegate.initialize(rsa, random == null ? new SecureRandom() : random);
            spec = next;
        } catch (GeneralSecurityException failure) {
            delegate = null;
            throw new InvalidAlgorithmParameterException("Cannot initialize software RSA generator", failure);
        }
    }

    @Override public KeyPair generateKeyPair() {
        if (spec == null) throw new IllegalStateException("Generator not initialized");
        try {
            KeyPair pair = darwinDelegate != null ? darwinDelegate.generateKeyPair() : delegate.generateKeyPair();
            Certificate certificate = HostKeyStoreProvider.selfSignedCertificate(
                pair, spec, "SHA256withRSA", SHA256_WITH_RSA_OID);
            HostKeyStoreProvider.savePair(spec.getKeystoreAlias(), pair.getPrivate(), certificate);
            return pair;
        } catch (GeneralSecurityException failure) {
            throw new ProviderException("Cannot generate software RSA key", failure);
        }
    }
}
