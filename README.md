# TSMP3 v3.01

Convierte audio de YouTube a MP3 en Windows 10 y 11 de 64 bits. El programa ocupa **2,80 MB** y funciona con un único ejecutable portable.

[**Descargar TSMP3.exe**](https://github.com/joaquin018/tsmp3/releases/download/v3.01/TSMP3.exe) · [Sitio web](https://tsmp3.i7l.cl/) · [Verificar SHA-256](https://github.com/joaquin018/tsmp3/releases/download/v3.01/SHA256SUMS.txt)

1. Abre `TSMP3.exe`.
2. Pega un enlace de YouTube, YouTube Music o Shorts y comprueba la miniatura.
3. Pulsa **Descargar MP3**. El archivo se guarda en **Descargas**. Si el nombre ya existe, se añade un número.

<img src="web/tsmp3.png" alt="Ventana principal de TSMP3 v3" width="300">

## Novedades de v3.01

Si YouTube rechaza el enlace durante la conversión, TSMP3 renueva la sesión y vuelve a intentarlo una vez. Así evita guardar un MP3 incompleto cuando se interrumpe la descarga por ese motivo.

## Cambios desde v2.0.2

El ejecutable pasó de 138.219.772 a 2.801.152 bytes, una reducción del **97,97 %**. La interfaz nativa de Windows y el motor en Rust se distribuyen en un solo ejecutable.

El motor compartido con TSMP3 Play procesa WebM/Opus y M4A/AAC por bloques mientras descarga. Escribe un MP3 a 320 kbps con el título y el autor del vídeo en etiquetas ID3. La calidad depende de la fuente. Se necesita conexión a Internet y un vídeo disponible con audio compatible.

## Compilar en Windows

Instala Rust estable para x64 MSVC, Visual Studio Build Tools con C++ y Windows SDK, CMake y NASM. El código del motor está incluido en `engine/`.

```powershell
git clone --branch master --depth 1 https://github.com/joaquin018/tsmp3.git
cd tsmp3
.\build_windows.cmd
.\run-tsmp3.cmd
```

La compilación genera `dist\TSMP3.exe` y `dist\SHA256SUMS.txt`. Puedes distribuir el ejecutable por separado. El checksum de GitHub corresponde al binario publicado.

## Componentes

La aplicación emplea [LAME](https://lame.sourceforge.io/) mediante mp3lame-encoder y mp3lame-sys, [libopus](https://opus-codec.org/), matroska-demuxer y Symphonia. Consulta los [avisos de terceros](licenses/) y las versiones fijadas en [Cargo.lock](Cargo.lock). Para recompilar con una biblioteca modificada puedes sustituir su dependencia mediante [patch de Cargo](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html) y ejecutar `cargo build --release`.

El código y el ejecutable de la [versión 2.0.2](https://github.com/joaquin018/tsmp3/releases/tag/v2.0.2) siguen disponibles en GitHub.
