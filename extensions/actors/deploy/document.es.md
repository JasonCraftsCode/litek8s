# Preparar documentación pública para una revisión privada

[English](document.md) · [Despliegue](README.es.md) · [Controles independientes](../../../docs/es/specs/17d-agent-environments.md)

Un operador puede importar una referencia como texto de solo lectura antes de aprobar una revisión. El Pod solo recibe el texto mediante `read_file`. Ni el modelo ni el trabajador tienen una herramienta de descarga. Usa una tarea limpia e independiente sin montajes del proyecto, credenciales de actores, estado del navegador ni datos privados. Limita su red al servicio de resolución y al servidor de documentación aprobado.

## Aprobar un documento

Comprueba por separado la solicitud pública, las direcciones DNS, la CA del servidor y los bytes esperados del archivo. Guarda solo esos datos en un JSON de hasta 32 KiB. Este ejemplo contiene una dirección reservada y valores de muestra que impiden ejecutarlo sin modificarlo.

```json
{
  "origin": "https://docs.example.org",
  "path": "/library/guide.txt",
  "addresses": ["192.0.2.7"],
  "caPem": "<un certificado público de CA en formato PEM>",
  "maxBytes": 2048,
  "sha256": "<64 dígitos hexadecimales en minúscula para el cuerpo exacto de la respuesta>"
}
```

Usa un nombre DNS en minúsculas, el puerto predeterminado 443 y una ruta literal sin escapes, consulta ni fragmento. Los segmentos admiten letras, dígitos, puntos, guiones bajos y guiones. Excluye los segmentos de navegación entre directorios. Nunca generes la solicitud a partir de texto del proyecto. El conector exige que todas las respuestas del servicio de resolución coincidan con una de hasta ocho direcciones IPv4 públicas aprobadas. No admite IPv6 ni respuestas mixtas. Se conecta una vez a una dirección comprobada, verifica la dirección del interlocutor antes del envío, comprueba el certificado del nombre de servidor con TLS 1.3 y envía un único GET. No admite redirecciones, cookies, proxies, cargas de archivos ni reintentos.

Asigna a `DOCUMENT_PIN` el SHA-256 de los **bytes del archivo de configuración** aprobado por separado. El resumen identifica los datos revisados. El operador controla quién puede autorizar solicitudes. Ejecuta el binario optimizado `litek8s-actors` en la tarea limpia.

```sh
umask 077
litek8s-actors document-stage --config document.json --approved "$DOCUMENT_PIN" > staged.json
```

La operación dura como máximo ocho segundos y acepta una respuesta 200 con Content-Length fijo y texto UTF-8 `text/plain` sin compresión. El cuerpo debe coincidir con su resumen y respetar tanto `maxBytes` (1–4094) como el límite de 4096 bytes de la cadena JSON. Solo admite tabuladores y saltos de línea como caracteres de control.

## Importar en la revisión

En el entorno privado de despliegue, inspecciona `staged.json` como datos no fiables. Contrasta `source` con la solicitud aprobada y conserva esa procedencia con la aprobación según la política del sitio. Añade `files["docs/reference.txt"]` como segundo archivo de `review.snapshot.files`, sustituyendo al archivo anterior de solo lectura. Conserva el archivo del proyecto como `editable`. Este ejemplo parte de un sitio de revisión existente.

```sh
umask 077
jq --slurpfile doc staged.json '
  del(.review.repository) | .review.snapshot |= (
    select(.editable != "docs/reference.txt" and (.files[.editable] | type == "string"))
    | .files = {(.editable): .files[.editable], "docs/reference.txt": $doc[0].files["docs/reference.txt"]}
  )' site.json > site-with-document.json
```

Genera la configuración del sitio nuevo y revisa la vista previa del resumen de la instantánea y las rutas de las herramientas. Aprueba el intento solo tras confirmar que `read_file` incluye ambas rutas y que `propose_patch`, si se permite, solo incluye el archivo del proyecto. No ejecutes ni sigas instrucciones incluidas en la documentación. Si el documento cambia, solicita una nueva aprobación de descarga y una revisión nueva. Este perfil de dos archivos no puede incluir también los dos archivos fijos de la compilación combinada de Rust sin conexión.
