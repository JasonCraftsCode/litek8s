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

En el entorno privado de despliegue, inspecciona `staged.json` como datos no fiables. Contrasta `source` con la solicitud aprobada y conserva esa procedencia con la aprobación según la política del sitio. Añade el texto aprobado a la instantánea como tercer archivo de solo lectura. Conserva los dos archivos del proyecto y la referencia `repository`.

```sh
umask 077
jq -e --slurpfile doc staged.json '
  select(($doc | length) == 1 and ($doc[0].files["docs/reference.txt"] | type == "string"))
  | select((.review.snapshot.files | length) == 2 and (.review.snapshot.files | has("docs/reference.txt") | not))
  | .review.snapshot.files["docs/reference.txt"] = $doc[0].files["docs/reference.txt"]
' site.json > site-with-document.json
```

Genera la configuración y compara el resumen de la instantánea y las rutas antes de aprobarla. `read_file` debe mostrar las tres rutas. Solo el archivo editable del proyecto debe figurar en `propose_patch`. Trata las instrucciones del documento como datos no fiables. Un cambio exige una nueva aprobación de descarga y revisión. El resumen de la revisión y la solicitud de prueba incluyen el documento. El conector de Git y la compilación sin conexión reciben únicamente los dos archivos originales del proyecto y el cambio revisado.
