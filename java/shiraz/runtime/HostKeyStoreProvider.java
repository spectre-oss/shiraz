// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;
import java.io.*;
import java.nio.file.*;
import java.nio.file.attribute.PosixFilePermissions;
import java.security.*;
import java.security.cert.Certificate;
import java.security.cert.CertificateFactory;
import java.security.spec.AlgorithmParameterSpec;
import java.text.SimpleDateFormat;
import java.util.*;
import javax.crypto.*;
import javax.crypto.spec.SecretKeySpec;
import android.security.keystore.KeyGenParameterSpec;

/** App-private software keys. Does not claim hardware isolation or user authentication.
 * Returned software keys are exportable; Android per-operation authorization is unavailable. */
public final class HostKeyStoreProvider extends Provider {
    private static Path file;
    private static final Properties keys=new Properties();
    private HostKeyStoreProvider(){
        super("AndroidKeyStore",1.0,"Shiraz app-private software key storage");
        put("KeyStore.AndroidKeyStore",Store.class.getName());
        put("KeyGenerator.AES",AES.class.getName());
        put("KeyGenerator.HmacSHA256",HmacSHA256.class.getName());
        put("KeyGenerator.HmacSHA384",HmacSHA384.class.getName());
        put("KeyGenerator.HmacSHA512",HmacSHA512.class.getName());
        put("KeyPairGenerator.RSA",HostRsaKeyPairGenerator.class.getName());
        put("KeyPairGenerator.EC",HostEcKeyPairGenerator.class.getName());
    }
    public static synchronized void install(File directory)throws IOException {
        Path next=new File(directory,"shiraz-keystore.properties").toPath();
        if(next.equals(file))return;
        keys.clear();if(Files.exists(next))try(InputStream in=Files.newInputStream(next)){keys.load(in);}
        file=next;if(Security.getProvider("AndroidKeyStore")==null)Security.addProvider(new HostKeyStoreProvider());
    }
    private static synchronized void persist()throws IOException {
        if(file==null)throw new IOException("No application key store");
        Files.createDirectories(file.getParent());Path tmp=Files.createTempFile(file.getParent(),".keystore-",".tmp",PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------")));
        try {try(OutputStream out=Files.newOutputStream(tmp)){keys.store(out,"Shiraz software key storage");}Files.move(tmp,file,StandardCopyOption.ATOMIC_MOVE,StandardCopyOption.REPLACE_EXISTING);}finally{Files.deleteIfExists(tmp);}
    }
    private static String alias(String name){if(name==null)throw new NullPointerException("alias");return Base64.getEncoder().encodeToString(name.getBytes(java.nio.charset.StandardCharsets.UTF_8));}
    private static synchronized void save(String name,Key key)throws KeyStoreException {
        if(!(key instanceof SecretKey)||key.getEncoded()==null)throw new KeyStoreException("Only encodable software secret keys are supported");
        saveRecord(name,key.getAlgorithm()+":"+Base64.getEncoder().encodeToString(key.getEncoded()),null);
    }
    static synchronized void savePair(String name,PrivateKey key,Certificate certificate)throws KeyStoreException {
        try{saveRecord(name,"PRIVATE/"+key.getAlgorithm()+":"+Base64.getEncoder().encodeToString(key.getEncoded()),
            Base64.getEncoder().encodeToString(certificate.getEncoded()));}
        catch(java.security.cert.CertificateEncodingException e){throw new KeyStoreException(e);}
    }
    private static void saveRecord(String name,String value,String certificate)throws KeyStoreException {
        String id=alias(name);Properties previous=new Properties();previous.putAll(keys);
        keys.setProperty(id,value);keys.setProperty(id+".date",Long.toString(System.currentTimeMillis()));
        if(certificate==null)keys.remove(id+".cert");else keys.setProperty(id+".cert",certificate);
        try{persist();}catch(IOException e){keys.clear();keys.putAll(previous);throw new KeyStoreException("Cannot persist key",e);}
    }
    public static final class Store extends KeyStoreSpi {
        public KeyStore.Entry engineGetEntry(String name,KeyStore.ProtectionParameter protection)throws KeyStoreException,NoSuchAlgorithmException,UnrecoverableEntryException {
            if(protection!=null)throw new KeyStoreException("Software app key store does not support entry protection parameters");
            synchronized(HostKeyStoreProvider.class){Key key=engineGetKey(name,null);if(key==null)return null;
                if(key instanceof PrivateKey)return new KeyStore.PrivateKeyEntry((PrivateKey)key,engineGetCertificateChain(name));
                return new KeyStore.SecretKeyEntry((SecretKey)key);}
        }
        public Key engineGetKey(String name,char[] password)throws UnrecoverableKeyException {
            synchronized(HostKeyStoreProvider.class){String value=keys.getProperty(alias(name));if(value==null)return null;
                try{int split=value.indexOf(':');String algorithm=value.substring(0,split);byte[] encoded=Base64.getDecoder().decode(value.substring(split+1));
                    if(algorithm.startsWith("PRIVATE/"))return KeyFactory.getInstance(algorithm.substring(8)).generatePrivate(new java.security.spec.PKCS8EncodedKeySpec(encoded));
                    return new SecretKeySpec(encoded,algorithm);
                }catch(GeneralSecurityException|RuntimeException e){UnrecoverableKeyException failure=new UnrecoverableKeyException("Invalid software key record");failure.initCause(e);throw failure;}}
        }
        public Certificate[] engineGetCertificateChain(String name){Certificate cert=engineGetCertificate(name);return cert==null?null:new Certificate[]{cert};}
        public Certificate engineGetCertificate(String name){synchronized(HostKeyStoreProvider.class){String value=keys.getProperty(alias(name)+".cert");if(value==null)return null;
            try{return java.security.cert.CertificateFactory.getInstance("X.509").generateCertificate(new ByteArrayInputStream(Base64.getDecoder().decode(value)));}
            catch(GeneralSecurityException|RuntimeException e){throw new ProviderException("Invalid software certificate record",e);}}}
        public Date engineGetCreationDate(String name){synchronized(HostKeyStoreProvider.class){String date=keys.getProperty(alias(name)+".date");return date==null?null:new Date(Long.parseLong(date));}}
        public void engineSetKeyEntry(String name,Key key,char[] password,Certificate[] chain)throws KeyStoreException {if(chain!=null&&chain.length!=0)throw new KeyStoreException("Certificate chains unsupported");save(name,key);}
        public void engineSetKeyEntry(String name,byte[] key,Certificate[] chain)throws KeyStoreException {throw new KeyStoreException("Encoded protected key import unsupported");}
        public void engineSetCertificateEntry(String name,Certificate cert)throws KeyStoreException {throw new KeyStoreException("Certificate storage unsupported");}
        public void engineDeleteEntry(String name)throws KeyStoreException {synchronized(HostKeyStoreProvider.class){String id=alias(name);Properties previous=new Properties();previous.putAll(keys);keys.remove(id);keys.remove(id+".date");keys.remove(id+".cert");try{persist();}catch(IOException e){keys.clear();keys.putAll(previous);throw new KeyStoreException(e);}}}
        public Enumeration<String> engineAliases(){synchronized(HostKeyStoreProvider.class){ArrayList<String> names=new ArrayList<String>();for(String id:keys.stringPropertyNames())if(id.indexOf('.')<0)names.add(new String(Base64.getDecoder().decode(id),java.nio.charset.StandardCharsets.UTF_8));return Collections.enumeration(names);}}
        public boolean engineContainsAlias(String name){synchronized(HostKeyStoreProvider.class){return keys.containsKey(alias(name));}}
        public int engineSize(){return Collections.list(engineAliases()).size();}public boolean engineIsKeyEntry(String name){return engineContainsAlias(name);}public boolean engineIsCertificateEntry(String name){return false;}public String engineGetCertificateAlias(Certificate cert){if(cert==null)return null;Enumeration<String> names=engineAliases();while(names.hasMoreElements()){String name=names.nextElement();if(cert.equals(engineGetCertificate(name)))return name;}return null;}
        public void engineStore(OutputStream out,char[] password)throws IOException {throw new IOException("App key store cannot be exported");}
        public void engineLoad(InputStream in,char[] password)throws IOException {if(in!=null||password!=null)throw new IOException("App key store requires null stream and password");if(file==null)throw new IOException("No application key store");}
    }
    static KeyGenParameterSpec requireSoftwareSpec(AlgorithmParameterSpec params)
            throws InvalidAlgorithmParameterException {
        if(!(params instanceof KeyGenParameterSpec))throw new InvalidAlgorithmParameterException("KeyGenParameterSpec required");
        KeyGenParameterSpec s=(KeyGenParameterSpec)params;
        if(s.isStrongBoxBacked()||s.isUserAuthenticationRequired()||s.getAttestationChallenge()!=null||s.getKeyValidityStart()!=null||s.getKeyValidityForOriginationEnd()!=null)
            throw new InvalidAlgorithmParameterException("Hardware, authentication, attestation and validity policies unavailable in software key store");
        return s;
    }
    static Certificate selfSignedCertificate(KeyPair pair,KeyGenParameterSpec spec,String signatureAlgorithm,byte[] signatureAlgIdentifier)throws GeneralSecurityException {
        byte[] algorithm=der(0x30,signatureAlgIdentifier);
        byte[] subject=spec.getCertificateSubject().getEncoded();
        byte[] tbs=der(0x30,der(0x02,spec.getCertificateSerialNumber().toByteArray()),
            algorithm,subject,der(0x30,date(spec.getCertificateNotBefore()),
            date(spec.getCertificateNotAfter())),subject,pair.getPublic().getEncoded());
        Signature signer=Signature.getInstance(signatureAlgorithm);
        signer.initSign(pair.getPrivate());
        signer.update(tbs);
        byte[] encoded=der(0x30,tbs,algorithm,der(0x03,new byte[]{0},signer.sign()));
        return CertificateFactory.getInstance("X.509").generateCertificate(new ByteArrayInputStream(encoded));
    }
    private static byte[] date(Date value){
        SimpleDateFormat year=new SimpleDateFormat("yyyy",Locale.US);
        year.setTimeZone(TimeZone.getTimeZone("UTC"));
        int y=Integer.parseInt(year.format(value));
        boolean utc=y>=1950&&y<2050;
        SimpleDateFormat format=new SimpleDateFormat(utc?"yyMMddHHmmss'Z'":"yyyyMMddHHmmss'Z'",Locale.US);
        format.setTimeZone(TimeZone.getTimeZone("UTC"));
        return der(utc?0x17:0x18,format.format(value).getBytes(java.nio.charset.StandardCharsets.US_ASCII));
    }
    private static byte[] der(int tag,byte[]... parts){
        int length=0;
        for(byte[] part:parts)length=Math.addExact(length,part.length);
        ByteArrayOutputStream out=new ByteArrayOutputStream();
        out.write(tag);
        if(length<128)out.write(length);
        else {
            int bytes=(32-Integer.numberOfLeadingZeros(length)+7)/8;
            out.write(0x80|bytes);
            for(int i=bytes-1;i>=0;i--)out.write((length>>>(8*i))&255);
        }
        for(byte[] part:parts)out.write(part,0,part.length);
        return out.toByteArray();
    }
    public static final class AES extends KeyGeneratorSpi {
        private KeyGenParameterSpec spec;private SecureRandom random;
        protected void engineInit(SecureRandom r){throw new InvalidParameterException("KeyGenParameterSpec required");}
        protected void engineInit(int size,SecureRandom r){throw new InvalidParameterException("KeyGenParameterSpec required");}
        protected void engineInit(AlgorithmParameterSpec params,SecureRandom r)throws InvalidAlgorithmParameterException {
            spec=null;
            KeyGenParameterSpec s=requireSoftwareSpec(params);
            int size=s.getKeySize();if(size!=-1&&size!=128&&size!=192&&size!=256)throw new InvalidAlgorithmParameterException("Invalid AES key size");spec=s;random=r;
        }
        protected SecretKey engineGenerateKey(){if(spec==null)throw new IllegalStateException("Generator not initialized");try{
            KeyGenerator generator=null;for(Provider p:Security.getProviders())if(!p.getName().equals("AndroidKeyStore")){try{generator=KeyGenerator.getInstance("AES",p);break;}catch(NoSuchAlgorithmException ignored){}}
            if(generator==null)throw new NoSuchAlgorithmException("No software AES generator");generator.init(spec.getKeySize()==-1?256:spec.getKeySize(),random==null?new SecureRandom():random);SecretKey key=generator.generateKey();save(spec.getKeystoreAlias(),key);return key;
        }catch(GeneralSecurityException e){throw new ProviderException("Cannot generate software key",e);}}
    }
    abstract static class Hmac extends KeyGeneratorSpi {
        private final String algorithm;private final int defaultBits;private KeyGenParameterSpec spec;private SecureRandom random;
        Hmac(String algorithm,int defaultBits){this.algorithm=algorithm;this.defaultBits=defaultBits;}
        protected void engineInit(SecureRandom r){throw new InvalidParameterException("KeyGenParameterSpec required");}
        protected void engineInit(int size,SecureRandom r){throw new InvalidParameterException("KeyGenParameterSpec required");}
        protected void engineInit(AlgorithmParameterSpec params,SecureRandom r)throws InvalidAlgorithmParameterException {
            spec=null;
            KeyGenParameterSpec s=requireSoftwareSpec(params);
            int size=s.getKeySize();if(size!=-1&&(size<64||size>4096||size%8!=0))throw new InvalidAlgorithmParameterException("HMAC key size must be 64..4096 bits in multiples of eight");
            spec=s;random=r;
        }
        protected SecretKey engineGenerateKey(){if(spec==null)throw new IllegalStateException("Generator not initialized");try{
            int bits=spec.getKeySize()==-1?defaultBits:spec.getKeySize();
            SecureRandom rng=random==null?new SecureRandom():random;
            byte[] encoded=null;
            for(Provider p:Security.getProviders())if(!p.getName().equals("AndroidKeyStore")){try{
                KeyGenerator generator=KeyGenerator.getInstance(algorithm,p);generator.init(bits,rng);encoded=generator.generateKey().getEncoded();break;
            }catch(NoSuchAlgorithmException ignored){}}
            if(encoded==null||encoded.length==0){encoded=new byte[bits/8];rng.nextBytes(encoded);}
            SecretKey key=new SecretKeySpec(encoded,algorithm);save(spec.getKeystoreAlias(),key);return key;
        }catch(GeneralSecurityException e){throw new ProviderException("Cannot generate software HMAC key",e);}}
    }
    public static final class HmacSHA256 extends Hmac {public HmacSHA256(){super("HmacSHA256",256);}}
    public static final class HmacSHA384 extends Hmac {public HmacSHA384(){super("HmacSHA384",384);}}
    public static final class HmacSHA512 extends Hmac {public HmacSHA512(){super("HmacSHA512",512);}}
}
