# VAQUITA

**Vendor-Agnostic QUick Image Tracker for Asteroids.** [Read in English](README.md)

O VAQUITA procura asteroides fracos demais para aparecer em uma única imagem. Ele testa muitas trajetórias possíveis, desloca uma sequência de imagens ao longo de cada uma e soma tudo. O que se perdia no ruído de cada pose aparece na soma. A técnica se chama shift-and-stack, ou synthetic tracking.

![À esquerda, uma pose isolada, sem nada que se destaque do ruído no centro; à direita, 133 poses somadas ao longo do movimento do asteroide, que aparece como um ponto nítido](docs/sum.png)

*2015 XW142, magnitude 21,7: uma pose de 30 s e 133 delas somadas ao longo do movimento. Dados: ZTF.*

O programa entrega **candidatos para revisão, nunca descobertas**, e não envia nada ao Minor Planet Center.

> Em desenvolvimento inicial. Lê imagens de diferença do ZTF e faz a busca na GPU, de qualquer marca, ou na CPU.

## Funciona?

Teste em uma sequência real: 133 poses de 30 s do ZTF, de 13/07/2018 (campo 283, CCD 6, quadrante 1). Uma pose sozinha chega a cerca de magnitude 20,4. Asteroides conhecidos com boa órbita e em pixels utilizáveis:

| Magnitude V | Conhecidos | Reencontrados nos três terços da sequência |
|---|---|---|
| até 20 | 14 | 12, mais o 2018 NE4 em uma busca à parte, para movimento rápido |
| 20 a 21 | 8 | 8 |
| 21 a 22 | 22 | 21 |
| 22 a 23 | 6 | 5 |
| acima de 23 | 3 | 0 |

Com LH de 10 ou mais, outros 25 candidatos não correspondem a nenhum asteroide conhecido com boa órbita. Um controle com as imagens embaralhadas no tempo deu 4 falsos no mesmo nível, depois de retirada a luz que objetos muito brilhantes deixam para trás. Esses candidatos não foram verificados no Minor Planet Center.

Para os mesmos dados de entrada, a busca dá a mesma verossimilhança que o [KBMOD](https://github.com/dirac-institute/kbmod), pixel a pixel (`tools/compare_kbmod.py`).

## Instalação

Os pacotes para Linux e Windows (64 bits) ficam em [Releases](https://github.com/hcristosm/vaquita/releases). Descompacte um deles e rode o `vaquita` por um terminal naquela pasta: `./vaquita --help` no Linux, `.\vaquita --help` no Windows. Os programas não são assinados, então o Windows pode mostrar um aviso na primeira vez. Para baixar dados é preciso o `curl`, já presente no Linux, no macOS e no Windows 10 ou posterior.

Para compilar por conta própria, é preciso ter o [Rust](https://rustup.rs).

```
git clone https://github.com/hcristosm/vaquita
cd vaquita
cargo build --release
```

O programa fica em `target/release/vaquita`. Linux e Windows são testados automaticamente.

## Uso

```
vaquita synth                                         # autoteste com imagens sintéticas
vaquita fetch 2018-07-13 283 6 1 zr data              # cerca de 1 GB do IRSA
vaquita search data --min-lh 5.5 --out found.csv      # cerca de 11 min na CPU de um notebook de 8 threads
vaquita search data --min-lh 5.5 --null 1 --out control.csv
vaquita match data found.csv control.csv              # compara com o SkyBoT
vaquita view data found.csv                           # abre os candidatos na janela
```

![A janela: mapa do céu e lista de candidatos, imagem do campo com os asteroides marcados e recortes do selecionado](docs/viewer.pt-BR.jpg)

*A sequência de validação na janela, com os asteroides conhecidos à mostra. Dados: ZTF.*

`vaquita view` abre uma janela com a imagem, a posição no céu e os candidatos com LH de 10 ou mais. Para cada um, mostra uma pose isolada ao lado da soma que cresce, e as três partes da sequência. Seus pareceres ficam salvos ao lado do arquivo CSV. Se o arquivo ainda não existir, dá para fazer a busca na própria janela e acompanhar o avanço. A janela funciona em português ou inglês, com um botão para trocar. Em máquinas sem tela, compile com `--no-default-features`. A janela precisa de um driver de vídeo com OpenGL 2.0 ou mais novo; os outros comandos não.

A busca usa a GPU quando há uma (Vulkan, DirectX 12 ou Metal) e a CPU nos outros casos. A GPU só escolhe a melhor trajetória de cada pixel; os números finais vêm sempre da CPU. `--gpu 0` desliga a GPU, e a variável `VAQUITA_GPU` escolhe uma por parte do nome.

`vaquita --help` lista as opções. A faixa de velocidade padrão serve para o cinturão principal naquele campo; outros campos precisam de `--vx` e `--vy` próprios.

## Como funciona

1. Lê as imagens de diferença e estima o ruído.
2. Correlaciona cada uma com sua PSF para obter as imagens psi e phi de Whidden et al. (2019).
3. Em cada posição do céu, retira o que fica constante na sequência e dá menos peso a estrelas mal subtraídas.
4. Soma psi e phi ao longo de cada trajetória. O deslocamento entre as poses faz parte da trajetória, então as imagens nunca são reamostradas.
5. Junta as trajetórias que tocam o mesmo objeto.
6. Mede cada candidato de novo em três partes da sequência que não compartilham imagens. Um objeto real precisa aparecer nas três, onde foi previsto e com o mesmo brilho.

## Créditos e licença

Escrito por Mateus Hcristos Leptokarydis. As fontes estão em [REFERENCES.md](REFERENCES.md); para citar o VAQUITA, use o DOI [10.5281/zenodo.25642850](https://doi.org/10.5281/zenodo.25642850), que leva sempre à versão mais recente, ou o DOI da versão que você usou, listado lá. Veja também o [CITATION.cff](CITATION.cff).

Licença [GNU AGPL v3 ou posterior](LICENSE).
